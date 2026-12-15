//! Samava — native Rust music player (formerly PocketFX, an HTML/CSS/JS app).
//! Fully offline: no network calls, telemetry, accounts or update checks.
//! The only online action is the GitHub button, which opens the owner's
//! profile in the default browser when clicked.
//!
//! Owner / source: SAMYARBAHRAMI — https://github.com/SAMYARBAHRAMI

#![cfg_attr(all(not(debug_assertions), not(test)), windows_subsystem = "windows")]

/// Counting allocator for the (ignored) 10k-library RAM measurement
/// test: tracks live requested heap bytes so the path-interning win
/// is measured, not estimated. Test builds only; the shipped binary
/// uses the system allocator untouched.
#[cfg(test)]
mod test_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicIsize, Ordering};

    pub static LIVE_BYTES: AtomicIsize = AtomicIsize::new(0);

    pub struct CountingAlloc;

    // SAFETY: forwards every operation to `System` unchanged and only
    // adjusts an atomic counter by the layout sizes involved.
    unsafe impl GlobalAlloc for CountingAlloc {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let ptr = System.alloc(layout);
            if !ptr.is_null() {
                LIVE_BYTES.fetch_add(layout.size() as isize, Ordering::Relaxed);
            }
            ptr
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            LIVE_BYTES.fetch_sub(layout.size() as isize, Ordering::Relaxed);
            System.dealloc(ptr, layout);
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            let new_ptr = System.realloc(ptr, layout, new_size);
            if !new_ptr.is_null() {
                LIVE_BYTES.fetch_add(
                    new_size as isize - layout.size() as isize,
                    Ordering::Relaxed,
                );
            }
            new_ptr
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let ptr = System.alloc_zeroed(layout);
            if !ptr.is_null() {
                LIVE_BYTES.fetch_add(layout.size() as isize, Ordering::Relaxed);
            }
            ptr
        }
    }
}

#[cfg(test)]
#[global_allocator]
static TEST_ALLOC: test_alloc::CountingAlloc = test_alloc::CountingAlloc;

mod analysis;
mod core;
mod cover;
mod dsp;
mod i18n;
mod media_session;
mod shared_path;
mod single_instance;
mod storage;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dsp::{AnalysisChunk, Params, EQ_LABELS};
use eframe::egui;
use rodio::{Decoder, OutputStream, OutputStreamBuilder, Sink, Source};
use shared_path::{shared_label, SharedPath};
use storage::{Playlist, SavedTrack};

const APP_NAME: &str = "Samava";
/// Reverse-DNS application id. One value everywhere it is needed so the
/// pieces cannot drift apart: the Wayland `app_id` (window -> desktop
/// entry / icon matching), the Linux `.desktop` file basename
/// (`packaging/linux/share/applications/io.github.samyarbahrami.samava.desktop`),
/// its hicolor icon name, the AppStream metainfo id, the macOS bundle
/// id and the MPRIS `DesktopEntry` property (media_session.rs).
const APP_ID: &str = "io.github.samyarbahrami.samava";
const GITHUB_URL: &str = "https://github.com/SAMYARBAHRAMI";
/// Owner's donate page (Daramet). Opened only when the user clicks the
/// Donate chip; Samava itself stays fully offline.
const DONATE_URL: &str = "https://daramet.com/SAMYARBAHRAMI";
/// Extensions matched in folder scans / the file picker. Explicitly picked
/// or dropped files are always attempted (decoder probes by content), so a
/// misnamed file can still play. Supported codecs are Symphonia's full set:
/// MP1/MP2/MP3, FLAC, WAV/PCM/ADPCM, AIFF/AIFC, OGG Vorbis, AAC/ALAC in
/// MP4/M4A, CAF, and audio tracks in MKV/WebM.
const AUDIO_EXTENSIONS: &[&str] = &[
    "mp1", "mp2", "mp3", "mpa", "wav", "wave", "flac", "ogg", "oga", "m4a", "mp4", "m4b", "m4r",
    "aac", "aif", "aiff", "aifc", "caf", "mkv", "mka", "webm", "weba", "3ga",
];

// Original palette (styles.css).
const BG: egui::Color32 = egui::Color32::from_rgb(0x10, 0x10, 0x18);
const SURFACE: egui::Color32 = egui::Color32::from_rgb(0x19, 0x19, 0x23);
const SURFACE_RAISED: egui::Color32 = egui::Color32::from_rgb(0x21, 0x21, 0x2e);
// Lightened in steps from 0x2c2b3a (1.3:1 on SURFACE): at 0x55516f
// the card/button boundary is 2.3:1 on SURFACE and 2.5:1 on BG —
// still a quiet hairline, but discernible for low-vision users
// (the fill difference and the text label identify the control too).
const LINE: egui::Color32 = egui::Color32::from_rgb(0x55, 0x51, 0x6f);
const TEXT: egui::Color32 = egui::Color32::from_rgb(0xf7, 0xf5, 0xff);
const MUTED: egui::Color32 = egui::Color32::from_rgb(0xa4, 0xa2, 0xb5);
// Lightened from 0x777589, which failed WCAG AA for normal text on
// every surface it sits on (3.5-4.2:1). 0x9a98b0 is >=4.8:1 even on
// the lightest fills it can land on (weak/hover widget fills,
// 0x2e2b40) and higher on BG/SURFACE/rows, while staying visibly
// quieter than MUTED. (Locked by a contrast unit test.)
const QUIET: egui::Color32 = egui::Color32::from_rgb(0x9a, 0x98, 0xb0);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(0xb4, 0x9b, 0xff);
const ACCENT_STRONG: egui::Color32 = egui::Color32::from_rgb(0x9a, 0x7a, 0xf5);
/// Darker accent for fills that carry light text (pressed/active
/// widget fill, text selection): TEXT on ACCENT_STRONG is only
/// 3.0:1, on ACCENT_DEEP it is 5.5:1 (WCAG AA).
const ACCENT_DEEP: egui::Color32 = egui::Color32::from_rgb(0x6d, 0x4f, 0xc2);
const MINT: egui::Color32 = egui::Color32::from_rgb(0x78, 0xdb, 0xc6);
const DANGER: egui::Color32 = egui::Color32::from_rgb(0xff, 0x82, 0x96);
/// Dark text on filled accent buttons.
const ON_ACCENT: egui::Color32 = egui::Color32::from_rgb(0x1b, 0x15, 0x30);
/// Translucent accent wash for selected rows / active cards.
const ACCENT_TINT: egui::Color32 = egui::Color32::from_rgba_premultiplied(20, 17, 28, 28);
/// Translucent mint wash for the Auto EQ card while it is on.
const MINT_TINT: egui::Color32 = egui::Color32::from_rgba_premultiplied(9, 17, 16, 20);

/// One library track. Path/title/artist are shared `Arc` handles:
/// the index, queue, favorites, selection and playlists clone the
/// handle instead of copying the string, so each distinct path and
/// label is allocated once (see shared_path.rs). Album/search text
/// are exact-size boxed strings (never mutated in place, and the
/// empty album allocates nothing).
#[derive(Clone)]
struct Track {
    path: SharedPath,
    title: Arc<str>,
    artist: Arc<str>,
    /// Embedded album tag once probed (empty until then). Persisted
    /// in the probe cache (storage::TrackCacheEntry), not playlists.
    album: Box<str>,
    size: u64,
    /// File mtime (Unix ns) at import, with `size` the probe-cache
    /// fingerprint; `UNKNOWN_MTIME_NS` when the filesystem reports
    /// no mtime (such tracks probe on every launch and are never
    /// cached). A sentinel instead of `Option` keeps `Track` 8 B
    /// smaller — 80 KB at 10k tracks.
    mtime_ns: i64,
    duration: Option<f64>,
    /// `META_*` bits: metadata settled (probed / validated cache
    /// hit) and title/artist provenance. One byte instead of three
    /// bools (which padded to 8). Only tag labels are written to
    /// the probe cache or synced over saved playlist labels: a
    /// filename guess must never overwrite a better label a
    /// playlist/M3U import supplied for an untagged file, and
    /// caching a guess would freeze it and suppress the real tags.
    meta_flags: u8,
    /// Normalized title + artist + album + file name, so search finds a
    /// track by any of them even after tags replace the filename guess.
    search_text: Box<str>,
    added_seq: u64,
}

/// `Track::mtime_ns` sentinel: filesystem reported no mtime.
const UNKNOWN_MTIME_NS: i64 = i64::MIN;
/// Duration/tags are settled (fresh probe or validated cache hit):
/// no probe needed, metadata may be written to the probe cache.
const META_PROBED: u8 = 1;
/// Title came from an embedded tag (or a cache entry recording it).
const META_TITLE_FROM_TAG: u8 = 2;
/// Artist came from an embedded tag (or a cache entry recording it).
const META_ARTIST_FROM_TAG: u8 = 4;

impl Track {
    fn probed(&self) -> bool {
        self.meta_flags & META_PROBED != 0
    }
    fn title_from_tag(&self) -> bool {
        self.meta_flags & META_TITLE_FROM_TAG != 0
    }
    fn artist_from_tag(&self) -> bool {
        self.meta_flags & META_ARTIST_FROM_TAG != 0
    }
}

/// Normalized, whitespace-free search haystack for one track: title,
/// artist, album and the literal file name (with extension). Stored
/// pre-stripped so a search keystroke is a plain `contains` per track
/// (see core::prepare_query), not an allocation per track.
fn build_search_text(title: &str, artist: &str, album: &str, path: &Path) -> Box<str> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    core::normalize_query(&format!("{title} {artist} {album} {file_name}")).into_boxed_str()
}

#[derive(Clone, Copy, PartialEq)]
enum FilterMode {
    All,
    Favorites,
    Playlists,
}

#[derive(Clone, Copy, PartialEq)]
enum SortMode {
    Title,
    Artist,
    Size,
    RecentlyAdded,
}

#[derive(Clone, Copy, PartialEq)]
enum PlayState {
    Stopped,
    Playing,
    Paused,
}

enum Action {
    PlayTrack(SharedPath),
    ToggleFavorite(SharedPath),
    AddToPlaylist(Vec<SharedPath>),
    RemoveTrack(SharedPath),
    PlayPlaylist(String, bool),
    DeletePlaylist(String),
    RemoveFromPlaylist(String, usize),
    /// Playlist id, track index, delta (-1 up / +1 down).
    MoveInPlaylist(String, usize, isize),
    PlayPlaylistTrack(String, SharedPath),
    ExportPlaylist(String),
    AddMusicToPlaylist(String),
    RenamePlaylist(String),
}

/// Playlist rename dialog state (draft name + one-shot focus request).
struct RenameDialog {
    playlist_id: String,
    draft: String,
    focus_pending: bool,
}

/// A track discovered/prepared off the UI thread (folder walk, stat and
/// filename split already done), ready to insert into the library.
struct PreparedTrack {
    path: SharedPath,
    title: Arc<str>,
    artist: Arc<str>,
    size: u64,
    mtime_ns: Option<i64>,
    search_text: Box<str>,
}

/// Build a library track from a prepared import, applying a
/// validated probe-cache entry when one matches the file's current
/// size+mtime. Returns the track and whether it still needs a
/// background probe. A cache hit (including a cached negative
/// result: no duration/tags) is exactly the state a fresh probe
/// would have produced, so search text is rebuilt from the cached
/// labels just as the probe-result path rebuilds it.
fn track_from_prepared(
    prepared: PreparedTrack,
    cached: Option<storage::TrackCacheEntry>,
    added_seq: u64,
) -> (Track, bool) {
    let cached = cached.filter(|entry| entry.matches(prepared.size, prepared.mtime_ns));
    match cached {
        Some(entry) => {
            let duration = entry.duration_seconds();
            let title_from_tag = entry.title.is_some();
            let artist_from_tag = entry.artist.is_some();
            let title = entry.title.unwrap_or(prepared.title);
            let artist = entry.artist.unwrap_or(prepared.artist);
            let album = entry.album.unwrap_or_default();
            let search_text = build_search_text(&title, &artist, &album, &prepared.path);
            (
                Track {
                    path: prepared.path,
                    title,
                    artist,
                    album,
                    size: prepared.size,
                    mtime_ns: prepared.mtime_ns.unwrap_or(UNKNOWN_MTIME_NS),
                    duration,
                    meta_flags: META_PROBED
                        | if title_from_tag {
                            META_TITLE_FROM_TAG
                        } else {
                            0
                        }
                        | if artist_from_tag {
                            META_ARTIST_FROM_TAG
                        } else {
                            0
                        },
                    search_text,
                    added_seq,
                },
                false,
            )
        }
        None => (
            Track {
                path: prepared.path,
                title: prepared.title,
                artist: prepared.artist,
                album: Box::default(),
                size: prepared.size,
                mtime_ns: prepared.mtime_ns.unwrap_or(UNKNOWN_MTIME_NS),
                duration: None,
                meta_flags: 0,
                search_text: prepared.search_text,
                added_seq,
            },
            true,
        ),
    }
}

/// Snapshot for the probe cache: every probed library track with a
/// usable fingerprint first (caller priority for the entry cap),
/// then cache entries for files not currently in the library, so
/// re-importing a folder later still hits the cache. Unprobed
/// tracks are excluded — their labels are filename guesses.
fn track_cache_snapshot(
    tracks: &[Track],
    leftover: &HashMap<SharedPath, storage::TrackCacheEntry>,
) -> Vec<storage::TrackCacheEntry> {
    let mut entries: Vec<storage::TrackCacheEntry> = tracks
        .iter()
        .filter(|track| track.probed())
        .filter_map(|track| {
            Some(storage::TrackCacheEntry {
                path: track.path.clone(),
                size: track.size,
                mtime_ns: (track.mtime_ns != UNKNOWN_MTIME_NS).then_some(track.mtime_ns)?,
                duration_ms: track
                    .duration
                    .filter(|d| d.is_finite() && *d > 0.0)
                    .map(|d| (d * 1_000.0).round() as u64)
                    .filter(|ms| *ms > 0),
                title: track.title_from_tag().then(|| track.title.clone()),
                artist: track.artist_from_tag().then(|| track.artist.clone()),
                album: (!track.album.is_empty()).then(|| track.album.clone()),
            })
        })
        .collect();
    entries.extend(leftover.values().cloned());
    entries
}

/// A cover texture in the bounded cache, with the art's mean colour
/// (halo tint) and pixel size (centre-crop UVs).
struct CachedCover {
    texture: egui::TextureHandle,
    average_rgb: [u8; 3],
    size: [u32; 2],
}

/// One async import job for the import worker. `generation` lets Clear
/// Library cancel jobs already walking: the worker compares it with
/// the shared counter and stops walking (not just discards batches),
/// so a cleared huge folder cannot delay the next import behind it.
struct ImportJob {
    id: u64,
    generation: u64,
    paths: Vec<SharedPath>,
}

enum ImportEvent {
    Batch { id: u64, tracks: Vec<PreparedTrack> },
    Done { id: u64, saw_any: bool },
}

/// UI-side bookkeeping for an in-flight async import.
struct ImportState {
    announce: bool,
    restore: bool,
    /// Files/folders/playlists handed to the process on the command
    /// line (file-manager "Open With", `Samava song.mp3`): when the
    /// import finishes, `open_queue` (every track it prepared, in
    /// order, duplicates included) starts playing.
    open_play: bool,
    /// Forwarded from a second launch (single_instance.rs): the user
    /// explicitly opened these while Samava was already running, so
    /// playback switches to them even if a track is playing. A
    /// startup open leaves this false — a track the user picked
    /// during the startup import wins instead.
    open_force: bool,
    open_queue: Vec<SharedPath>,
    generation: u64,
    added: usize,
}

/// Persisted queue context awaiting restore (kept verbatim so a save
/// before restore finishes cannot wipe it).
#[derive(Clone, Default)]
struct RestoreContext {
    queue: Vec<SharedPath>,
    base: Vec<SharedPath>,
    pos: usize,
}

/// Startup work deferred until after the first frame is drawn:
/// reconnecting saved tracks and loading the last track paused. The
/// window appears immediately; this then runs through the async
/// import worker, so a huge library never blocks the first paint.
struct PendingStartup {
    restore_paths: Vec<SharedPath>,
    /// Command-line paths to open and play (see `parse_cli_args`).
    open_paths: Vec<PathBuf>,
}

struct AddDialog {
    track_paths: Vec<SharedPath>,
    new_name: String,
    /// Set when opened from a playlist's self.tr(self.t().add_music_btn): pick tracks for it.
    target_playlist: Option<String>,
    picked: HashSet<SharedPath>,
}

type MissingCache = Option<(Instant, Vec<(String, usize, usize)>)>;
/// One missing-count sweep: (playlist id, its track paths). Paths are
/// shared handles, so building a job is Arc bumps, never string copies.
type MissingJob = Vec<(String, Vec<SharedPath>)>;
/// Sweep result rows: (playlist id, track count, missing count).
type MissingCounts = Vec<(String, usize, usize)>;

/// Next track's decoder, opened ahead of time by
/// `maybe_preload_next`, so the track change itself does no file
/// open / container probe on the UI thread. Keyed by queue
/// position and path: any queue/shuffle/repeat change that makes
/// it stale is detected by comparison and it is dropped unused.
struct PreloadedTrack {
    queue_pos: usize,
    path: SharedPath,
    decoder: Decoder<BufReader<File>>,
    duration: f64,
}

pub struct SamavaApp {
    params: Arc<Params>,
    analysis_tx: SyncSender<AnalysisChunk>,
    recycle_rx: Arc<std::sync::Mutex<Receiver<Vec<f32>>>>,
    stream: Option<OutputStream>,
    sink: Option<Sink>,
    /// Set by the cpal error callback when the output stream dies
    /// (headphones/Bluetooth unplugged, default device removed).
    /// `tick`/`toggle_play` recover by reopening the (new) default
    /// device and reloading the track at the same position instead
    /// of sitting in "Playing" silence forever.
    stream_error: Arc<AtomicBool>,
    /// Last stream-recovery attempt, for the anti-loop cooldown.
    stream_recovered_at: Option<Instant>,
    state: PlayState,
    track_started: Instant,
    end_failures: usize,

    tracks: Vec<Track>,
    /// Path -> index into `tracks`. Probe results, playlist updates,
    /// M3U export and now-playing lookups are O(1) instead of a linear
    /// scan per result (quadratic over a large library). Keys are the
    /// tracks' own shared handles, so the index adds no second copy
    /// of any path string.
    track_index: HashMap<SharedPath, usize>,
    filtered: Vec<usize>,
    filter_dirty: bool,
    search: String,
    filter_mode: FilterMode,
    sort_mode: SortMode,
    selected: HashSet<SharedPath>,
    added_counter: u64,

    playlists: Vec<Playlist>,
    favorites: HashSet<SharedPath>,
    /// Playlist currently open in the main view (None = music library).
    open_playlist: Option<String>,
    new_playlist_name: String,
    /// Cached missing-file counts per playlist: (checked_at, [(id, tracks, missing)]).
    missing_cache: MissingCache,
    /// Lazily spawned missing-count worker (see `count_missing`).
    /// The sweep stats every playlist track, which on a large
    /// library — or a slow/network drive — hitched the UI thread
    /// for tens of ms every 5 s while playing; it runs off-thread
    /// now and wakes the UI when fresh counts land. Lazy so an
    /// empty-library launch spawns no extra thread.
    missing_tx: Option<SyncSender<MissingJob>>,
    missing_rx: Option<Receiver<MissingCounts>>,
    missing_in_flight: bool,
    /// Earliest retry after a worker spawn/send failure, so a
    /// thread-starved system does not rebuild the job every frame.
    missing_retry_after: Option<Instant>,
    /// Lazy background duration probing (keeps --:-- out of the library
    /// without slowing startup or holding decoders in memory).
    duration_tx: Sender<SharedPath>,
    duration_rx: Receiver<(SharedPath, TrackInfo)>,
    pending_duration: Vec<SharedPath>,
    /// Probe requests sent but not yet answered; drives repainting so
    /// results land even while the app would otherwise idle.
    probes_outstanding: usize,
    /// Persisted probe results not yet consumed by an import, keyed
    /// by path. A validated hit is removed (the library track then
    /// carries the metadata and re-enters the snapshot on save), so
    /// a restored library does not keep a second copy of every
    /// entry in RAM; leftovers are files not in the library yet.
    track_cache: HashMap<SharedPath, storage::TrackCacheEntry>,
    /// Probe results landed since the last cache save dispatch.
    cache_dirty: bool,
    /// When the cache first became dirty (drives the settle /
    /// periodic save in `tick`).
    cache_dirty_since: Option<Instant>,
    /// Generation of the background cache save in flight, if any;
    /// its completion arrives on `cache_save_rx`.
    cache_save_in_flight: Option<u64>,
    cache_save_generation: u64,
    cache_save_tx: Sender<(u64, Result<(), String>)>,
    cache_save_rx: Receiver<(u64, Result<(), String>)>,
    /// Earliest next cache-save attempt after a failure.
    cache_save_retry_after: Option<Instant>,
    /// Async import worker (folder walks never freeze the UI).
    import_tx: Sender<ImportJob>,
    import_rx: Receiver<ImportEvent>,
    import_states: HashMap<u64, ImportState>,
    next_import_id: u64,
    /// Shared with the import worker; bumping it (Clear Library)
    /// cancels in-flight folder walks at the next entry.
    import_generation: Arc<AtomicU64>,
    /// Deferred startup restore (see PendingStartup) + frames drawn.
    pending_startup: Option<PendingStartup>,
    startup_frames_drawn: u8,
    /// Queue context to restore once the restore import completes;
    /// also the save fallback until then. Cleared when consumed or
    /// when the user clears the library / starts their own playback.
    restore_context: Option<RestoreContext>,
    /// Startup restore finished while a command-line open import was
    /// still in flight: the restored count, held so the last track is
    /// only loaded paused if the opened files turn out unplayable
    /// (an explicit open always wins over the paused restore).
    deferred_restore: Option<usize>,
    rename_dialog: Option<RenameDialog>,
    /// Cache of shaped Persian UI strings (reshaping every frame is wasteful).
    shaped_cache: std::cell::RefCell<HashMap<&'static str, String>>,
    /// Playlist id awaiting delete confirmation + when it was armed;
    /// expires so a stray first click long ago cannot make a later
    /// single click delete instantly.
    delete_confirm: Option<(String, Instant)>,
    add_dialog: Option<AddDialog>,

    current: Option<SharedPath>,
    queue: Vec<SharedPath>,
    /// Source order of the queue (library/favorites/playlist/search view)
    /// before shuffling, so toggling shuffle off restores it.
    queue_base: Vec<SharedPath>,
    queue_pos: usize,
    duration: f64,
    seek_drag: Option<f32>,
    /// Queue window visibility + one-shot scroll-to-current request.
    show_queue: bool,
    queue_scroll_pending: bool,
    /// One-shot request to scroll the side column to Sound Studio
    /// (its large button in Now Playing; the panel itself sits
    /// below the fold on short windows / high UI zoom).
    scroll_to_studio: bool,
    /// Pre-opened decoder for the track that plays next (gapless
    /// transition), plus the (pos, path) whose preload already
    /// failed so a missing/corrupt next file is not re-probed
    /// every frame; the real transition still tries and skips it.
    preloaded: Option<PreloadedTrack>,
    preload_failed_for: Option<(usize, SharedPath)>,
    /// Previous media-key states for edge detection (Windows poll;
    /// egui/winit drop media keys, see `poll_media_keys`).
    #[cfg(windows)]
    media_keys_down: [bool; 4],
    last_track: Option<SharedPath>,
    last_position: f64,

    volume: u32,
    volume_before_mute: u32,
    eq: [f32; 5],
    bass: f32,
    width_percent: f32,
    reverb_percent: f32,
    auto_eq: bool,
    /// "gentle" | "balanced" | "strong"
    auto_strength: String,
    /// UI zoom factor (Ctrl/Cmd +/−/0), persisted across launches.
    ui_zoom: f32,
    /// Last minimum window size sent to the OS (egui points), so the
    /// high-DPI/small-monitor clamp in `tick` only sends a viewport
    /// command when the value actually changes.
    last_min_inner_size: Option<egui::Vec2>,
    shuffle: bool,
    repeat: bool,

    lang: i18n::Lang,
    message: String,
    settings_dirty: bool,
    settings_changed_at: Instant,
    /// Earliest next save attempt after a failure (avoids retrying a
    /// failing write on every frame).
    save_retry_after: Option<Instant>,
    last_position_saved: Instant,
    github_texture: egui::TextureHandle,
    /// Cover art: on-demand worker + bounded LRU texture cache
    /// (None = probed, no art — draw the disc, don't re-probe).
    cover_tx: SyncSender<SharedPath>,
    cover_rx: Receiver<(SharedPath, Option<cover::CoverImage>)>,
    cover_cache: cover::LruCache<SharedPath, Option<CachedCover>>,
    cover_pending: HashSet<SharedPath>,
    /// OS media session (Windows SMTC / Linux MPRIS; inactive stub
    /// elsewhere or when unavailable). See media_session.rs.
    media_session: media_session::MediaSession,
    /// Repaint request for worker threads (cover art, probe-cache
    /// save) so they wake an idle window instead of the UI polling
    /// for their results with timed repaints.
    ui_wake: media_session::WakeFn,
    /// Single-instance primary claim + forwarded opens from second
    /// launches (None when unavailable: this process is a plain extra
    /// instance). Held for the app's lifetime; dropping it releases
    /// the claim. See single_instance.rs.
    instance: Option<single_instance::Instance>,
}

/// What has keyboard focus, for shortcut routing. egui only reports
/// the focused widget's id, so the app's text fields carry explicit
/// ids (see `text_field_id`) to tell typing apart from a focused
/// button/slider. The old guard ("any focus = no shortcuts") made
/// every shortcut die after clicking any button or slider.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FocusKind {
    None,
    /// Search / playlist-name fields: keys are text, never shortcuts.
    Text,
    /// A button, slider, chip…: Space/Enter/arrows belong to the
    /// widget (activate / adjust / move focus, standard egui
    /// behaviour), letter shortcuts still reach playback.
    Widget,
}

/// Stable ids for the four text fields, so `handle_keyboard` can
/// recognise text editing. Every `TextEdit` in the app must use one.
fn text_field_id(name: &str) -> egui::Id {
    egui::Id::new(("samava-text-field", name))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shortcut {
    TogglePlay,
    Next,
    Previous,
    SeekBy(f64),
    VolumeBy(i32),
    ToggleMute,
    ToggleQueue,
    FocusSearch,
}

/// Pure shortcut decision for one key press (unit-tested).
/// `ctrl_cmd` = Ctrl or Cmd, `repeat` = key auto-repeat event.
/// Toggle-style actions ignore repeats (holding Space/K/M must not
/// strobe play/pause/mute); seek/volume accept them.
fn shortcut_action(
    key: egui::Key,
    ctrl_cmd: bool,
    alt: bool,
    shift: bool,
    repeat: bool,
    focus: FocusKind,
) -> Option<Shortcut> {
    use egui::Key;
    if focus == FocusKind::Text || alt {
        return None;
    }
    if ctrl_cmd {
        if repeat {
            return None;
        }
        if key == Key::F {
            return Some(Shortcut::FocusSearch);
        }
        // Ctrl/Cmd+arrows: track change, only when no widget owns
        // the arrows (egui would also move focus with them).
        if focus != FocusKind::None {
            return None;
        }
        return match key {
            Key::ArrowRight => Some(Shortcut::Next),
            Key::ArrowLeft => Some(Shortcut::Previous),
            _ => None,
        };
    }
    match key {
        // Space activates a focused widget instead (egui fake
        // click); K is the always-available play/pause.
        Key::Space if focus == FocusKind::None && !shift && !repeat => Some(Shortcut::TogglePlay),
        Key::K if !repeat => Some(Shortcut::TogglePlay),
        Key::N if !repeat => Some(Shortcut::Next),
        Key::P if !repeat => Some(Shortcut::Previous),
        Key::M if !repeat => Some(Shortcut::ToggleMute),
        Key::Q if !repeat => Some(Shortcut::ToggleQueue),
        Key::J => Some(Shortcut::SeekBy(-10.0)),
        Key::L => Some(Shortcut::SeekBy(10.0)),
        // Plain arrows seek/volume only when nothing is focused;
        // otherwise they adjust the focused slider / move focus.
        Key::ArrowRight if focus == FocusKind::None && !shift => Some(Shortcut::SeekBy(5.0)),
        Key::ArrowLeft if focus == FocusKind::None && !shift => Some(Shortcut::SeekBy(-5.0)),
        Key::ArrowUp if focus == FocusKind::None && !shift => Some(Shortcut::VolumeBy(5)),
        Key::ArrowDown if focus == FocusKind::None && !shift => Some(Shortcut::VolumeBy(-5)),
        _ => None,
    }
}

impl SamavaApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        open_paths: Vec<PathBuf>,
        instance: Option<single_instance::Instance>,
    ) -> Self {
        setup_style(&cc.egui_ctx);
        let github_texture = cc.egui_ctx.load_texture(
            "github-mark",
            egui::ColorImage::from_rgba_unmultiplied(
                [64, 64],
                include_bytes!("../assets/github_64.rgba"),
            ),
            egui::TextureOptions::LINEAR,
        );

        let mut settings = storage::load();
        // Restore the saved text/UI size before the first frame.
        cc.egui_ctx.options_mut(|o| {
            o.zoom_factor = settings
                .ui_zoom
                .clamp(storage::UI_ZOOM_MIN, storage::UI_ZOOM_MAX);
        });
        let params = Arc::new(Params::default());
        params.set_volume(settings.volume as f32 / 100.0);
        for (i, db) in settings.eq_db.iter().enumerate() {
            params.set_eq(i, *db);
        }
        params.set_bass(settings.bass_db);
        params.set_width(settings.width_percent / 100.0);
        params.set_reverb(settings.reverb_percent / 100.0);
        params
            .auto_enabled
            .store(settings.auto_eq, Ordering::Relaxed);
        params.set_auto_strength(strength_factor(&settings.auto_strength));

        let (analysis_tx, analysis_rx) = sync_channel::<AnalysisChunk>(2);
        let (recycle_tx, recycle_rx) = channel::<Vec<f32>>();
        analysis::spawn(params.clone(), analysis_rx, recycle_tx);
        let (duration_tx, duration_rx) = spawn_duration_worker();
        let (cache_save_tx, cache_save_rx) = channel::<(u64, Result<(), String>)>();
        // Probed metadata from previous launches; validated per file
        // (size+mtime) as tracks are imported, so stale entries for
        // changed files simply re-probe.
        let track_cache: HashMap<SharedPath, storage::TrackCacheEntry> =
            storage::load_track_cache()
                .into_iter()
                .map(|entry| (entry.path.clone(), entry))
                .collect();
        let import_generation = Arc::new(AtomicU64::new(0));
        let (import_tx, import_rx) = spawn_import_worker(import_generation.clone());
        // Workers wake the UI when results land, so an idle /
        // paused window needs no polling repaint while they work.
        let wake_ctx = cc.egui_ctx.clone();
        let ui_wake: media_session::WakeFn =
            std::sync::Arc::new(move || wake_ctx.request_repaint());
        let (cover_tx, cover_rx) = spawn_cover_worker(ui_wake.clone());

        // Reconnect saved music — but not here. Statting thousands of
        // playlist/favorite/queue paths and opening the audio device
        // before the first frame made startup feel frozen; the window
        // now paints first, then `update` enqueues this restore on the
        // async import worker (probing follows from there, as before).
        // Queue paths are restored too, so the full queue context —
        // not just the last track — comes back into the library.
        // De-duplicated (normalized) up front: playlist + favorites +
        // queue + queue_base overlap heavily, and every duplicate used
        // to cost the import worker a stat + search-text build before
        // insertion discarded it (31k preparations for a 10k library).
        // Handles, not copies: settings were interned at load, so
        // these clones share the playlists'/favorites'/queue's one
        // allocation per path, and the tracks built from them keep
        // sharing it. De-duplication follows filesystem identity
        // (case-folded on Windows/macOS).
        let mut restore: Vec<SharedPath> = Vec::new();
        let mut restore_seen: HashSet<SharedPath> = HashSet::new();
        let mut push_restore = |raw: &SharedPath, restore: &mut Vec<SharedPath>| {
            let path = raw.normalized();
            if restore_seen.insert(path.clone()) {
                restore.push(path);
            }
        };
        for playlist in &settings.playlists {
            for track in &playlist.tracks {
                push_restore(&track.path, &mut restore);
            }
        }
        for raw in settings
            .favorites
            .iter()
            .chain(settings.last_queue.iter())
            .chain(settings.last_queue_base.iter())
            .chain(settings.last_track.iter())
        {
            push_restore(raw, &mut restore);
        }
        drop(restore_seen);
        // Move (not clone) the big collections out of `settings`: at
        // 10k tracks the clones doubled the startup memory peak, and
        // the allocator keeps those pages for the process lifetime.
        let restore_context = RestoreContext {
            queue: std::mem::take(&mut settings.last_queue),
            base: std::mem::take(&mut settings.last_queue_base),
            pos: settings.last_queue_pos,
        };
        let open_playlist = valid_open_playlist(&settings.playlists, settings.open_playlist.take());
        for playlist in &mut settings.playlists {
            playlist.tracks.shrink_to_fit();
        }
        settings.playlists.shrink_to_fit();

        // OS media session: SMTC needs our HWND on Windows; MPRIS
        // needs nothing but the session bus. The wake callback lets
        // OS commands repaint (and thus be drained) while idle.
        #[cfg(windows)]
        let media_hwnd = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match cc.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(handle)) => Some(handle.hwnd.get()),
                _ => None,
            }
        };
        #[cfg(not(windows))]
        let media_hwnd: Option<isize> = None;
        // Forwarded opens must wake an idle/paused window so they are
        // drained (and played) immediately, not on the next frame the
        // user happens to cause.
        if let Some(instance) = &instance {
            // Poison-tolerant: a panicked wake callback must not
            // silently disable forwarded-open wakeups for good.
            *instance.wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(ui_wake.clone());
        }
        let media_session = media_session::MediaSession::new(ui_wake.clone(), media_hwnd);

        let mut app = SamavaApp {
            params,
            analysis_tx,
            recycle_rx: Arc::new(std::sync::Mutex::new(recycle_rx)),
            stream: None,
            sink: None,
            stream_error: Arc::new(AtomicBool::new(false)),
            stream_recovered_at: None,
            state: PlayState::Stopped,
            track_started: Instant::now(),
            end_failures: 0,
            tracks: Vec::new(),
            track_index: HashMap::new(),
            filtered: Vec::new(),
            filter_dirty: true,
            search: String::new(),
            filter_mode: FilterMode::All,
            sort_mode: match settings.sort.as_str() {
                "artist" => SortMode::Artist,
                "size" => SortMode::Size,
                "recent" => SortMode::RecentlyAdded,
                _ => SortMode::Title,
            },
            selected: HashSet::new(),
            added_counter: 0,
            playlists: std::mem::take(&mut settings.playlists),
            favorites: std::mem::take(&mut settings.favorites)
                .into_iter()
                .collect(),
            open_playlist,
            missing_cache: None,
            missing_tx: None,
            missing_rx: None,
            missing_in_flight: false,
            missing_retry_after: None,
            duration_tx,
            duration_rx,
            pending_duration: Vec::new(),
            probes_outstanding: 0,
            track_cache,
            cache_dirty: false,
            cache_dirty_since: None,
            cache_save_in_flight: None,
            cache_save_generation: 0,
            cache_save_tx,
            cache_save_rx,
            cache_save_retry_after: None,
            import_tx,
            import_rx,
            import_states: HashMap::new(),
            next_import_id: 1,
            import_generation,
            pending_startup: None,
            startup_frames_drawn: 0,
            restore_context: None,
            deferred_restore: None,
            rename_dialog: None,
            shaped_cache: std::cell::RefCell::new(HashMap::new()),
            new_playlist_name: String::new(),
            delete_confirm: None,
            add_dialog: None,
            current: None,
            queue: Vec::new(),
            queue_base: Vec::new(),
            queue_pos: 0,
            duration: 0.0,
            seek_drag: None,
            show_queue: false,
            scroll_to_studio: false,
            queue_scroll_pending: false,
            preloaded: None,
            preload_failed_for: None,
            #[cfg(windows)]
            media_keys_down: [false; 4],
            last_track: settings.last_track.take(),
            last_position: settings.last_position_seconds,
            volume: core::clamp_volume(settings.volume as f64),
            volume_before_mute: settings.volume_before_mute,
            eq: settings.eq_db,
            bass: settings.bass_db,
            width_percent: settings.width_percent,
            reverb_percent: settings.reverb_percent,
            auto_eq: settings.auto_eq,
            auto_strength: std::mem::take(&mut settings.auto_strength),
            ui_zoom: settings.ui_zoom,
            last_min_inner_size: None,
            shuffle: core::resolve_shuffle_repeat(settings.shuffle, settings.repeat).0,
            repeat: core::resolve_shuffle_repeat(settings.shuffle, settings.repeat).1,
            lang: i18n::Lang::from_code(&settings.language),
            message: String::new(),
            settings_dirty: false,
            settings_changed_at: Instant::now(),
            save_retry_after: None,
            last_position_saved: Instant::now(),
            github_texture,
            cover_tx,
            cover_rx,
            cover_cache: cover::LruCache::new(cover::CACHE_ENTRIES),
            cover_pending: HashSet::new(),
            media_session,
            ui_wake,
            instance,
        };

        app.message = app.tr(app.t().ready);
        app.restore_context = Some(restore_context);
        app.pending_startup = Some(PendingStartup {
            restore_paths: restore,
            open_paths,
        });
        app
    }

    /// After the first frame: enqueue the deferred startup restore.
    /// Safe against early interaction — tracks merge de-duplicated,
    /// and the last track is only loaded if the user has not already
    /// started playing something else (see finish_startup_restore).
    fn begin_startup_restore(&mut self) {
        let Some(pending) = self.pending_startup.take() else {
            return;
        };
        // Command-line open (file manager / terminal): expand any
        // .m3u/.m3u8 arguments into their entries first. The import
        // itself is async like every other import; playback starts
        // from `finish_open_import` when it lands.
        let had_open = !pending.open_paths.is_empty();
        let open = expand_open_paths(&pending.open_paths);
        if had_open && open.is_empty() {
            self.message = self.pick(
                "No playable tracks were found in that selection.".to_string(),
                "در آن انتخاب آهنگ قابل پخشی پیدا نشد.".to_string(),
            );
        }
        if pending.restore_paths.is_empty() && open.is_empty() {
            // Nothing to import: load the last track paused right
            // away — unless the open attempt above already explained
            // itself, in which case keep that message (the restore
            // still loads, it just does not overwrite the message
            // because `restored` is 0 and no track was reconnected).
            self.finish_startup_restore(0);
            return;
        }
        if !pending.restore_paths.is_empty() {
            self.start_import(pending.restore_paths, false, true);
        }
        if !open.is_empty() {
            self.start_import_inner(open, false, false, true, false);
        }
    }

    /// A command-line open import finished: play its queue from the
    /// first track. An explicit open wins over the paused startup
    /// restore; if nothing opened is playable, the deferred restore
    /// (or the never-started empty restore) runs instead so the app
    /// still comes up exactly as a plain launch would.
    fn finish_open_import(&mut self, queue: Vec<SharedPath>, force: bool) {
        // Startup open: if the user already picked something while
        // the import ran, their playback wins and the opened tracks
        // are just in the library now. Forwarded open (`force`): the
        // user explicitly opened these in the file manager while
        // Samava was running, so playback switches to them.
        if force || self.current.is_none() {
            if !queue.is_empty() {
                // A corrupt/missing first file must not sink the whole
                // open: try the next entries (bounded — with no audio
                // device every attempt fails the same way).
                for candidate in queue.iter().take(32) {
                    let candidate = candidate.clone();
                    if self.play_from_list(&candidate, queue.clone()) {
                        self.restore_context = None;
                        self.deferred_restore = None;
                        return;
                    }
                }
            }
            self.message = self.pick(
                "No playable tracks were found in that selection.".to_string(),
                "در آن انتخاب آهنگ قابل پخشی پیدا نشد.".to_string(),
            );
            if self.current.is_some() {
                // A forwarded open that turned out unplayable must
                // not disturb the track that is already playing (or
                // trigger the paused startup restore over it).
                return;
            }
        }
        if let Some(restored) = self.deferred_restore.take() {
            self.finish_startup_restore(restored);
        } else if self.restore_context.is_some()
            && !self.import_states.values().any(|state| state.restore)
        {
            // Restore had no paths to import, so it never started;
            // run its finish now that the open attempt is settled.
            // (If a restore import is still in flight it finishes
            // on its own and sees no open import pending any more.)
            self.finish_startup_restore(0);
        }
    }

    /// Restore import finished: announce, then load the last track
    /// paused with its full queue context (persisted order/position,
    /// or a context derived for settings from older versions).
    fn finish_startup_restore(&mut self, restored: usize) {
        // An explicit command-line open is still importing: defer
        // until it settles (see finish_open_import) so the paused
        // last track never flashes up before the opened file plays.
        if self.import_states.values().any(|state| state.open_play) {
            self.deferred_restore = Some(restored);
            return;
        }
        let context = self.restore_context.take().unwrap_or_default();
        // The user already picked something to play: their queue wins,
        // and their "Playing …" message is not overwritten.
        if self.current.is_some() {
            return;
        }
        if restored > 0 {
            self.message = self.pick(
                format!(
                    "Restored {restored} track{} from your playlists.",
                    if restored == 1 { "" } else { "s" }
                ),
                format!("{restored} آهنگ از لیست‌های پخش شما بازیابی شد."),
            );
        }
        let Some(last) = self.last_track.clone() else {
            return;
        };
        if !self.track_index.contains_key(&last) {
            return; // last file is gone; nothing to load paused
        }
        let (queue, base, pos) = self.restored_queue(&context, &last);
        let position = self.last_position;
        if self.start_track_at(&last, queue, pos, false) {
            self.queue_base = base;
            if position > 1.0 {
                self.seek_to(position);
            }
        }
    }

    /// Build the restored (queue, queue_base, queue_pos) for `last`:
    /// the persisted context filtered to files that reconnected, or —
    /// for older settings with no persisted queue — the open playlist
    /// / favorites / restored library order containing the track.
    fn restored_queue(
        &self,
        context: &RestoreContext,
        last: &SharedPath,
    ) -> (Vec<SharedPath>, Vec<SharedPath>, usize) {
        let exists = |path: &SharedPath| self.track_index.contains_key(path);
        if let Some(restored) = restore_queue_context(context, last, &exists) {
            return restored;
        }
        // Derived context, in the order the user most likely left off:
        // the playlist they had open, then favorites, then the whole
        // restored library (insertion order = playlist/favorite order).
        let open_paths: Vec<SharedPath> = self
            .open_playlist
            .as_ref()
            .and_then(|id| self.playlists.iter().find(|p| &p.id == id))
            .map(|playlist| {
                playlist
                    .tracks
                    .iter()
                    .map(|t| t.path.clone())
                    .filter(|p| exists(p))
                    .collect()
            })
            .unwrap_or_default();
        let favorite_paths: Vec<SharedPath> = self
            .tracks
            .iter()
            .map(|t| t.path.clone())
            .filter(|p| self.favorites.contains(p))
            .collect();
        let library_paths: Vec<SharedPath> = self.tracks.iter().map(|t| t.path.clone()).collect();
        for candidate in [open_paths, favorite_paths, library_paths] {
            if candidate.iter().any(|p| p == last) {
                if self.shuffle {
                    // Mirror play_from_list: track first, rest shuffled,
                    // source order kept as the base.
                    let queue = core::make_queue(&candidate, Some(last), true);
                    return (queue, candidate, 0);
                }
                let pos = candidate.iter().position(|p| p == last).unwrap_or(0);
                return (candidate.clone(), candidate, pos);
            }
        }
        (vec![last.clone()], vec![last.clone()], 0)
    }

    fn t(&self) -> &'static i18n::Strings {
        i18n::strings(self.lang)
    }

    /// Localize + shape a static UI string for display.
    fn tr(&self, text: &'static str) -> String {
        if self.lang == i18n::Lang::Fa {
            if let Some(cached) = self.shaped_cache.borrow().get(text) {
                return cached.clone();
            }
            let shaped = i18n::shape(text);
            self.shaped_cache.borrow_mut().insert(text, shaped.clone());
            shaped
        } else {
            text.to_string()
        }
    }

    /// Pick a bilingual dynamic message (already formatted) for display.
    fn pick(&self, en: String, fa: String) -> String {
        if self.lang == i18n::Lang::Fa {
            i18n::shape(&fa)
        } else {
            en
        }
    }

    /// Lazy form for per-frame labels: only the displayed language
    /// is formatted (the other was an allocation thrown away every
    /// frame, per card/row).
    fn pick_lazy(&self, en: impl FnOnce() -> String, fa: impl FnOnce() -> String) -> String {
        if self.lang == i18n::Lang::Fa {
            i18n::shape(&fa())
        } else {
            en()
        }
    }

    /// Persian UI mirrors panel headers and chip rows (title on the right,
    /// secondary actions on the left). Media rows and seek/volume sliders
    /// intentionally stay left-to-right, as in most Persian players.
    fn is_rtl(&self) -> bool {
        self.lang == i18n::Lang::Fa
    }

    fn trailing_layout(&self) -> egui::Layout {
        if self.is_rtl() {
            egui::Layout::left_to_right(egui::Align::Center)
        } else {
            egui::Layout::right_to_left(egui::Align::Center)
        }
    }

    /// Eyebrow + title block, aligned to the reading-start edge.
    fn title_block(&self, ui: &mut egui::Ui, eyebrow_text: String, title: String, size: f32) {
        self.title_block_reserved(ui, eyebrow_text, title, size, 0.0);
    }

    /// `title_block` leaving `reserve` points for a trailing item in
    /// the same header row (see `text_block_reserved`).
    fn title_block_reserved(
        &self,
        ui: &mut egui::Ui,
        eyebrow_text: String,
        title: String,
        size: f32,
        reserve: f32,
    ) {
        text_block_reserved(
            self.is_rtl(),
            ui,
            &[
                (eyebrow_text, 10.0, ACCENT, true),
                (title, size, TEXT, true),
            ],
            reserve,
        );
    }

    fn mark_dirty(&mut self) {
        self.settings_dirty = true;
        self.settings_changed_at = Instant::now();
    }

    fn save_settings_now(&mut self) {
        if let Some(current) = &self.current {
            self.last_track = Some(current.clone());
            // Only a playing/paused track owns the live position.
            // After Finished/Stop, `last_position` was deliberately
            // reset to 0, but the params position still holds the
            // end/stop point — copying it here resurrected that
            // point on the next launch (restored paused at the very
            // end of the track, or mid-track after Stop).
            if self.state != PlayState::Stopped {
                self.last_position = self.params.position_seconds();
            }
        }
        // Shared handles serialize as plain strings, so saving (every
        // few seconds while playing) no longer clones the favorites
        // and both queue orders into fresh `String`s first — at 10k
        // tracks that was ~25k string allocations per save.
        let mut favorites: Vec<SharedPath> = self.favorites.iter().cloned().collect();
        favorites.sort_by_cached_key(|p| p.to_string_lossy().into_owned());
        // Persist the full queue context. Until startup restore has
        // run, the live queue is still empty — save the pending
        // context verbatim instead of wiping it.
        let empty_queue: Vec<SharedPath> = Vec::new();
        let (last_queue, last_queue_base, last_queue_pos): (&[SharedPath], &[SharedPath], usize) =
            if !self.queue.is_empty() {
                (&self.queue, &self.queue_base, self.queue_pos)
            } else if let Some(context) = &self.restore_context {
                (&context.queue, &context.base, context.pos)
            } else {
                (&empty_queue, &empty_queue, 0)
            };
        let settings = storage::SettingsRef {
            volume: self.volume,
            volume_before_mute: self.volume_before_mute,
            eq_db: self.eq,
            bass_db: self.bass,
            width_percent: self.width_percent,
            reverb_percent: self.reverb_percent,
            auto_eq: self.auto_eq,
            shuffle: self.shuffle,
            repeat: self.repeat,
            playlists: &self.playlists,
            favorites: &favorites,
            last_track: self.last_track.as_ref(),
            last_position_seconds: self.last_position,
            last_queue,
            last_queue_base,
            last_queue_pos,
            language: self.lang.code(),
            sort: match self.sort_mode {
                SortMode::Title => "title",
                SortMode::Artist => "artist",
                SortMode::Size => "size",
                SortMode::RecentlyAdded => "recent",
            },
            open_playlist: self.open_playlist.as_deref(),
            auto_strength: &self.auto_strength,
            ui_zoom: self.ui_zoom,
        };
        match storage::save_ref(&settings) {
            Ok(()) => {
                self.settings_dirty = false;
                self.save_retry_after = None;
            }
            Err(e) => {
                self.save_retry_after = Some(Instant::now() + Duration::from_secs(30));
                self.message = self.pick(
                    format!("Couldn't save settings: {e}"),
                    format!("ذخیره تنظیمات ممکن نشد: {e}"),
                )
            }
        }
        // Keep the position sidecar at least as new as the settings
        // file just written, so load never has to guess which is
        // fresher. Best-effort: if this fails, the stale sidecar is
        // older than settings.json and is ignored on load, and if
        // the settings save itself failed, a same-track sidecar
        // still preserves the position.
        if let Some(last_track) = &self.last_track {
            let _ = storage::save_playback_state(last_track, self.last_position);
        }
    }

    /// Position-only save while playing: the tiny sidecar instead of
    /// rewriting every playlist in settings.json every few seconds.
    /// Silent on failure — the next full save (pause, track change,
    /// exit) surfaces real storage errors, and a failed sidecar
    /// write only costs a few seconds of position after a crash.
    fn save_position_sidecar(&mut self) {
        if let Some(current) = &self.current {
            self.last_track = Some(current.clone());
            self.last_position = self.params.position_seconds();
            let _ = storage::save_playback_state(current, self.last_position);
        }
    }

    fn mark_cache_dirty(&mut self) {
        if !self.cache_dirty {
            self.cache_dirty = true;
            self.cache_dirty_since = Some(Instant::now());
        }
    }

    /// Dispatch a background probe-cache save (serialize + write +
    /// fsync off the UI thread; a 10k-entry cache is ~2 MB). The
    /// completion message clears/retries the dirty flag in `tick`.
    fn dispatch_cache_save(&mut self) {
        if self.cache_save_in_flight.is_some() {
            return;
        }
        self.cache_save_generation = self.cache_save_generation.wrapping_add(1).max(1);
        let generation = self.cache_save_generation;
        let entries = track_cache_snapshot(&self.tracks, &self.track_cache);
        let tx = self.cache_save_tx.clone();
        let wake = self.ui_wake.clone();
        let spawned = std::thread::Builder::new()
            .name("samava-track-cache".to_string())
            .spawn(move || {
                // A panic in the save must still report completion,
                // or cache_save_in_flight would strand every later
                // background save until exit.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    storage::save_track_cache(entries, generation)
                }))
                .unwrap_or_else(|_| Err("track cache save panicked".to_string()));
                let _ = tx.send((generation, result));
                // Completion (or failure -> retry) is handled in
                // tick; wake an idle window so it is not stranded
                // until the next user-caused frame.
                wake();
            });
        match spawned {
            Ok(_) => {
                self.cache_dirty = false;
                self.cache_dirty_since = None;
                self.cache_save_in_flight = Some(generation);
            }
            Err(_) => {
                // Could not spawn: keep the dirty flag and retry
                // later rather than hitching the UI on a sync write.
                self.cache_save_retry_after = Some(Instant::now() + Duration::from_secs(30));
            }
        }
    }

    /// Synchronous cache flush for exit: the newest snapshot, with
    /// a generation above any background save still in flight, so
    /// storage's generation guard makes this write win.
    fn flush_track_cache(&mut self) {
        if !self.cache_dirty && self.cache_save_in_flight.is_none() {
            return;
        }
        self.cache_save_generation = self.cache_save_generation.wrapping_add(1).max(1);
        let generation = self.cache_save_generation;
        let entries = track_cache_snapshot(&self.tracks, &self.track_cache);
        let _ = storage::save_track_cache(entries, generation);
        self.cache_dirty = false;
        self.cache_dirty_since = None;
    }

    // --- Library import ---

    fn is_audio_path(path: &Path) -> bool {
        is_audio_path(path)
    }

    /// Insert a prepared track (de-duplicated via the path index).
    fn add_prepared_track(&mut self, prepared: PreparedTrack) -> bool {
        if self.track_index.contains_key(&prepared.path) {
            return false;
        }
        self.added_counter += 1;
        self.track_index
            .insert(prepared.path.clone(), self.tracks.len());
        // Consume any persisted probe result for this path. A
        // validated hit needs no background probe at all — the big
        // launch win for a restored library; a fingerprint mismatch
        // (file changed since it was probed) discards the stale
        // entry and probes as before.
        let cached = self.track_cache.remove(&prepared.path);
        let (track, needs_probe) = track_from_prepared(prepared, cached, self.added_counter);
        if needs_probe {
            self.pending_duration.push(track.path.clone());
        }
        self.tracks.push(track);
        true
    }

    fn add_track_file_forced(&mut self, path: SharedPath, force: bool) -> bool {
        let path = path.normalized();
        if self.track_index.contains_key(&path) || (!force && !Self::is_audio_path(&path)) {
            return false;
        }
        match prepare_track(path) {
            Some(prepared) => self.add_prepared_track(prepared),
            None => false,
        }
    }

    /// Synchronous import for internal, already-known file lists
    /// (playing a playlist, M3U entries) where the tracks must exist
    /// before the next step. User-facing file/folder/drop imports go
    /// through `start_import` instead, so walking a large folder
    /// never freezes the UI. Returns new count.
    fn import_paths(&mut self, paths: Vec<SharedPath>, announce: bool) -> usize {
        let mut added = 0usize;
        let saw_any = !paths.is_empty();
        for path in paths {
            if path.is_dir() {
                for entry in walk_import_dir(&path) {
                    // Symlinked audio files count: file_type() does
                    // not follow links, so a folder of links to a
                    // music drive imported as empty. Symlinked
                    // directories are still not descended (loop
                    // safety, follow_links(false) above).
                    if (entry.file_type().is_file()
                        || (entry.file_type().is_symlink() && entry.path().is_file()))
                        && self.add_track_file_forced(
                            SharedPath::from_path_buf(entry.into_path()),
                            false,
                        )
                    {
                        added += 1;
                    }
                }
            } else if self.add_track_file_forced(path, true) {
                // Explicitly picked/dropped files are attempted even with an
                // unknown extension; the decoder probes by content.
                added += 1;
            }
        }
        if added > 0 {
            self.filter_dirty = true;
            if self.reconcile_shared_paths() {
                self.mark_dirty();
            }
        }
        if announce {
            self.announce_import(added, saw_any);
        }
        added
    }

    /// Point playlist/favorite handles at the library tracks' own
    /// allocations after an import. Entries loaded from settings or
    /// an M3U file start with their own spelling/allocation; once
    /// the track exists, the entry should share the track's path
    /// (canonical spelling, one allocation) and — where the saved
    /// title/artist already match the track's — its labels too.
    /// One pass over playlist entries per completed import, never
    /// per frame or per track. Returns whether any saved label
    /// changed (the caller then persists settings): a track whose
    /// metadata came from the probe cache is already settled, so
    /// its tag labels replace stale saved ones here, exactly as a
    /// fresh probe result would. Unprobed tracks never overwrite
    /// saved labels with their filename guess.
    fn reconcile_shared_paths(&mut self) -> bool {
        if self.playlists.is_empty() && self.favorites.is_empty() {
            return false;
        }
        let mut labels_changed = false;
        if !self.favorites.is_empty() {
            let tracks = &self.tracks;
            let index = &self.track_index;
            let favorites = std::mem::take(&mut self.favorites);
            self.favorites = favorites
                .into_iter()
                .map(|favorite| {
                    index
                        .get(&favorite)
                        .and_then(|&i| tracks.get(i))
                        .map(|track| track.path.clone())
                        .unwrap_or(favorite)
                })
                .collect();
        }
        let tracks = &self.tracks;
        let index = &self.track_index;
        for playlist in &mut self.playlists {
            for saved in &mut playlist.tracks {
                let Some(track) = index.get(&saved.path).and_then(|&i| tracks.get(i)) else {
                    continue;
                };
                if !saved.path.ptr_eq(&track.path) {
                    saved.path = track.path.clone();
                }
                if track.probed()
                    && ((track.title_from_tag() && saved.title != track.title)
                        || (track.artist_from_tag() && saved.artist != track.artist))
                {
                    if track.title_from_tag() {
                        saved.title = track.title.clone();
                    }
                    if track.artist_from_tag() {
                        saved.artist = track.artist.clone();
                    }
                    labels_changed = true;
                } else {
                    if saved.title == track.title && !Arc::ptr_eq(&saved.title, &track.title) {
                        saved.title = track.title.clone();
                    }
                    if saved.artist == track.artist && !Arc::ptr_eq(&saved.artist, &track.artist) {
                        saved.artist = track.artist.clone();
                    }
                }
            }
        }
        labels_changed
    }

    fn announce_import(&mut self, added: usize, saw_any: bool) {
        if added > 0 {
            self.message = self.pick(
                format!(
                    "{added} track{} added to your library.",
                    if added == 1 { "" } else { "s" }
                ),
                format!("{added} آهنگ به کتابخانه شما اضافه شد."),
            );
        } else if saw_any {
            self.message = self.pick(
                "No new supported audio files were found in that selection.".to_string(),
                "فایل صوتی پشتیبانی‌شده جدیدی در آن انتخاب پیدا نشد.".to_string(),
            );
        }
    }

    /// Enqueue an async import: the worker walks folders and prepares
    /// tracks off-thread; batches stream back and are inserted a
    /// bounded number per frame in `tick`. Falls back to a synchronous
    /// import if the worker is unavailable.
    fn start_import(&mut self, paths: Vec<SharedPath>, announce: bool, restore: bool) {
        self.start_import_inner(paths, announce, restore, false, false);
    }

    fn start_import_inner(
        &mut self,
        paths: Vec<SharedPath>,
        announce: bool,
        restore: bool,
        open_play: bool,
        open_force: bool,
    ) {
        if paths.is_empty() {
            if restore {
                self.finish_startup_restore(0);
            } else if open_play {
                self.finish_open_import(Vec::new(), open_force);
            } else if announce {
                self.announce_import(0, false);
            }
            return;
        }
        let id = self.next_import_id;
        self.next_import_id = self.next_import_id.wrapping_add(1).max(1);
        self.import_states.insert(
            id,
            ImportState {
                announce,
                restore,
                open_play,
                open_force,
                open_queue: Vec::new(),
                generation: self.import_generation.load(Ordering::Relaxed),
                added: 0,
            },
        );
        if announce {
            self.message = self.pick(
                "Adding music…".to_string(),
                "در حال افزودن موسیقی…".to_string(),
            );
        }
        let job = ImportJob {
            id,
            generation: self.import_generation.load(Ordering::Relaxed),
            paths,
        };
        if let Err(error) = self.import_tx.send(job) {
            // Worker thread failed to start/died: never lose the import,
            // fall back to doing it synchronously with the returned paths.
            self.import_states.remove(&id);
            let saw_any = !error.0.paths.is_empty();
            // For an open import, remember the explicit files so the
            // synchronous fallback can still build a play queue
            // (folder contents are in the library either way).
            let open_candidates: Vec<SharedPath> = if open_play {
                error
                    .0
                    .paths
                    .iter()
                    .filter(|path| path.is_file())
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            let added = self.import_paths(error.0.paths, false);
            if restore {
                self.finish_startup_restore(added);
            } else if open_play {
                let queue = open_candidates
                    .into_iter()
                    .map(|path| path.normalized())
                    .filter(|path| self.track_index.contains_key(path))
                    .collect();
                self.finish_open_import(queue, open_force);
            } else if announce {
                self.announce_import(added, saw_any);
            }
        }
    }

    /// Drain async import events, bounded per frame so inserting a
    /// huge folder stays smooth; leftovers wait in the channel and a
    /// repaint is requested while any import is in flight.
    fn drain_import_events(&mut self, ctx: &egui::Context) {
        // ~16 batches of 128 per frame: insertion is a hash insert +
        // push, so this stays a few ms, while the slower repaint
        // cadence below means far fewer full-window redraws (the real
        // cost of a big import, especially on software rendering).
        let mut budget = 2048usize;
        while budget > 0 {
            let event = match self.import_rx.try_recv() {
                Ok(event) => event,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // Worker died mid-job (its per-job catch_unwind
                    // cannot cover a panic in the send/wake glue):
                    // settle every in-flight import with what
                    // already landed instead of repainting forever
                    // with restore/open never finishing.
                    self.finish_imports_after_worker_death();
                    break;
                }
            };
            match event {
                ImportEvent::Batch { id, tracks } => {
                    budget = budget.saturating_sub(tracks.len().max(1));
                    let Some(state) = self.import_states.get(&id) else {
                        continue;
                    };
                    if state.generation != self.import_generation.load(Ordering::Relaxed) {
                        continue; // cancelled by Clear Library
                    }
                    // Open imports remember every prepared track (even
                    // ones already in the library) as the play queue.
                    let open_paths: Vec<SharedPath> = if state.open_play {
                        tracks.iter().map(|track| track.path.clone()).collect()
                    } else {
                        Vec::new()
                    };
                    let mut added = 0usize;
                    for prepared in tracks {
                        if self.add_prepared_track(prepared) {
                            added += 1;
                        }
                    }
                    if added > 0 {
                        self.filter_dirty = true;
                    }
                    if added > 0 || !open_paths.is_empty() {
                        if let Some(state) = self.import_states.get_mut(&id) {
                            state.added += added;
                            state.open_queue.extend(open_paths);
                        }
                    }
                }
                ImportEvent::Done { id, saw_any } => {
                    if let Some(state) = self.import_states.remove(&id) {
                        self.finish_import_state(state, saw_any);
                    }
                    if self.import_states.is_empty() {
                        // Growth-doubling left up to ~60% spare capacity
                        // in the big collections; hand it back once the
                        // import settles instead of holding it forever.
                        self.tracks.shrink_to_fit();
                        self.track_index.shrink_to_fit();
                        self.pending_duration.shrink_to_fit();
                    }
                }
            }
        }
        if !self.import_states.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    /// Settle one finished import (normal Done, or worker death):
    /// reconcile shared handles, then restore/open/announce exactly
    /// as the Done path always did. Cancelled (Clear Library)
    /// imports settle silently.
    fn finish_import_state(&mut self, state: ImportState, saw_any: bool) {
        if state.generation != self.import_generation.load(Ordering::Relaxed) {
            return;
        }
        if state.added > 0 && self.reconcile_shared_paths() {
            self.mark_dirty();
        }
        if state.restore {
            self.finish_startup_restore(state.added);
        } else if state.open_play {
            self.finish_open_import(state.open_queue, state.open_force);
        } else if state.announce {
            self.announce_import(state.added, saw_any);
        }
    }

    /// Import worker thread is gone with jobs in flight: settle
    /// them in job order (restore before the startup open, so the
    /// open still wins playback) with whatever batches landed.
    /// Removing one state at a time keeps finish_startup_restore's
    /// "open still importing" deferral working.
    fn finish_imports_after_worker_death(&mut self) {
        if self.import_states.is_empty() {
            // Disconnected is permanent once the worker is gone;
            // this runs per frame, so idle frames must stay free
            // (no repeated shrink_to_fit churn).
            return;
        }
        let mut ids: Vec<u64> = self.import_states.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            if let Some(state) = self.import_states.remove(&id) {
                // Jobs are only enqueued with non-empty paths.
                self.finish_import_state(state, true);
            }
        }
        if self.import_states.is_empty() {
            self.tracks.shrink_to_fit();
            self.track_index.shrink_to_fit();
            self.pending_duration.shrink_to_fit();
        }
    }

    fn pick_files(&mut self) {
        // Native dialog: logical (unshaped) text — the OS shapes
        // Persian itself; display-shaped text would garble there.
        let picked = rfd::FileDialog::new()
            .set_title(self.t().add_music)
            .add_filter(self.t().add_music, AUDIO_EXTENSIONS)
            .pick_files();
        if let Some(files) = picked {
            self.start_import(
                files.into_iter().map(SharedPath::from_path_buf).collect(),
                true,
                false,
            );
        }
    }

    fn pick_folder(&mut self) {
        if let Some(folder) = rfd::FileDialog::new()
            .set_title(self.t().add_folder)
            .pick_folder()
        {
            self.start_import(vec![SharedPath::from_path_buf(folder)], true, false);
        }
    }

    /// Ask the cover worker for a track's art unless it is already
    /// cached (including the negative "no art" result) or in flight.
    /// Called for the playing track and the next queue entry only —
    /// the library at large is never probed for pictures.
    fn ensure_cover(&mut self, path: &SharedPath) {
        // `get`, not `contains`: the playing/next track must stay
        // most-recently-used, or prefetches could evict the art on
        // screen and force a pointless re-probe of the same file.
        if self.cover_cache.get(path).is_some() {
            return;
        }
        // Bounded queue + try_send: rapid skipping used to pile an
        // unbounded stack of stale cover requests (and pending
        // entries) ahead of the track actually on screen. A full
        // queue just retries next frame — ensure_cover runs every
        // frame for the playing/next track, and the worker wakes
        // the UI as results land.
        queue_cover_request(&self.cover_tx, &mut self.cover_pending, path);
    }

    /// Queue one missing-count sweep on the background worker,
    /// spawning it on first use. Building the job clones shared
    /// path handles only; the stats themselves happen off-thread.
    fn dispatch_missing_refresh(&mut self) {
        if self.playlists.is_empty() {
            self.missing_cache = Some((Instant::now(), Vec::new()));
            return;
        }
        if self.missing_tx.is_none() {
            let (tx, rx) = spawn_missing_worker(self.ui_wake.clone());
            self.missing_tx = Some(tx);
            self.missing_rx = Some(rx);
        }
        let job: MissingJob = self
            .playlists
            .iter()
            .map(|playlist| {
                (
                    playlist.id.clone(),
                    playlist
                        .tracks
                        .iter()
                        .map(|track| track.path.clone())
                        .collect(),
                )
            })
            .collect();
        match self.missing_tx.as_ref().map(|tx| tx.send(job)) {
            Some(Ok(())) => {
                self.missing_in_flight = true;
                self.missing_retry_after = None;
            }
            _ => {
                // Worker failed to start or died: drop the channels
                // (a later dispatch respawns) and back off instead
                // of rebuilding the job on every frame.
                self.missing_tx = None;
                self.missing_rx = None;
                self.missing_in_flight = false;
                self.missing_retry_after = Some(Instant::now() + Duration::from_secs(30));
            }
        }
    }

    /// Collect a finished missing-count sweep, if one landed.
    /// Results whose (id, track count) signature no longer matches
    /// the playlists are discarded; the panel's staleness check
    /// then dispatches a fresh sweep on the next frame.
    fn drain_missing_counts(&mut self) {
        let Some(rx) = &self.missing_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(counts) => {
                self.missing_in_flight = false;
                let matches = counts.len() == self.playlists.len()
                    && counts
                        .iter()
                        .zip(&self.playlists)
                        .all(|((id, count, _), playlist)| {
                            id == &playlist.id && *count == playlist.tracks.len()
                        });
                if matches {
                    self.missing_cache = Some((Instant::now(), counts));
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.missing_tx = None;
                self.missing_rx = None;
                self.missing_in_flight = false;
                self.missing_retry_after = Some(Instant::now() + Duration::from_secs(30));
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    fn track_by_path(&self, path: &SharedPath) -> Option<&Track> {
        self.track_index
            .get(path)
            .and_then(|&index| self.tracks.get(index))
            .filter(|track| track.path == *path)
    }

    fn track_by_path_mut(&mut self, path: &SharedPath) -> Option<&mut Track> {
        let index = *self.track_index.get(path)?;
        self.tracks
            .get_mut(index)
            .filter(|track| track.path == *path)
    }

    /// Rebuild the path index after a removal shifted track indices.
    fn rebuild_track_index(&mut self) {
        self.track_index = index_tracks(&self.tracks);
    }

    fn rebuild_filtered(&mut self) {
        // Prepare the query once; haystacks are stored pre-normalized,
        // so filtering is plain substring tests per track (token-AND,
        // any order — see core::prepare_query).
        let query = core::prepare_query(&self.search);
        // Reuse the previous index buffer: rebuilds happen per
        // search keystroke and per import/probe batch, and a fresh
        // Vec was an 80 KB allocation each time at 10k tracks.
        let mut indices = std::mem::take(&mut self.filtered);
        indices.clear();
        indices.extend(0..self.tracks.len());
        if !query.is_empty() || self.filter_mode == FilterMode::Favorites {
            indices.retain(|&i| {
                let t = &self.tracks[i];
                (self.filter_mode != FilterMode::Favorites || self.favorites.contains(&t.path))
                    && query.matches(&t.search_text)
            });
        }
        sort_track_indices(&self.tracks, &mut indices, self.sort_mode);
        // Hand back spare capacity after a big shrink (Clear
        // Library, narrow search) instead of holding the peak.
        if indices.capacity() > indices.len() * 4 + 1024 {
            indices.shrink_to_fit();
        }
        self.filtered = indices;
        self.filter_dirty = false;
    }

    // --- Playback ---

    fn ensure_audio(&mut self) -> bool {
        if self.stream.is_some() && !self.stream_error.load(Ordering::Relaxed) {
            return true;
        }
        // No stream yet, or the existing one died (device unplugged
        // / default output removed): drop it and its sink, then open
        // the current default device. The error callback only sets
        // a flag — recovery (reload at position) happens on the UI
        // thread in `recover_audio_stream`, never in the callback.
        self.sink = None;
        self.stream = None;
        self.stream_error.store(false, Ordering::Relaxed);
        let flag = self.stream_error.clone();
        let opened = OutputStreamBuilder::from_default_device()
            .map(|builder| {
                builder.with_error_callback(move |_| {
                    flag.store(true, Ordering::Relaxed);
                })
            })
            .and_then(|builder| builder.open_stream())
            // Fall back to rodio's any-device search (no error flag
            // on that stream, but playing beats not playing).
            .or_else(|_| OutputStreamBuilder::open_default_stream());
        match opened {
            Ok(stream) => {
                self.stream = Some(stream);
                true
            }
            Err(e) => {
                self.message = self.pick(
                    format!("No audio output device available: {e}"),
                    format!("دستگاه خروجی صدا در دسترس نیست: {e}"),
                );
                false
            }
        }
    }

    /// The output stream died (headphones/Bluetooth disconnected,
    /// default device changed under us). Reopen the current default
    /// device and reload the track at the same position, resuming
    /// if it was playing. A second failure inside the cooldown
    /// pauses instead of looping reloads on a broken device.
    fn recover_audio_stream(&mut self, resume: bool) {
        if !self.stream_error.load(Ordering::Relaxed) {
            return;
        }
        let position = self.params.position_seconds();
        let cooling_down = self
            .stream_recovered_at
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
        self.stream_recovered_at = Some(Instant::now());
        self.sink = None;
        self.stream = None;
        // Clear after dropping: disposing a dead stream can itself
        // invoke the error callback, which must not re-arm recovery
        // (it would immediately hit the cooldown and pause).
        self.stream_error.store(false, Ordering::Relaxed);
        if cooling_down {
            self.state = PlayState::Paused;
            self.last_position = position;
            self.message = self.pick(
                "Audio output disconnected. Press Play to retry on the current device.".to_string(),
                "خروجی صدا قطع شد. برای تلاش دوباره روی دستگاه فعلی، پخش را بزن.".to_string(),
            );
            self.mark_dirty();
            return;
        }
        let Some(current) = self.current.clone() else {
            return;
        };
        let (queue, pos) = if self.queue.is_empty() {
            (vec![current.clone()], 0)
        } else {
            (self.queue.clone(), self.queue_pos)
        };
        if self.start_track_at(&current, queue, pos, resume) {
            if position > 0.5 {
                self.seek_to(position);
            }
            self.message = self.pick(
                "Audio device changed — continuing on the new output.".to_string(),
                "دستگاه صدا عوض شد — ادامه پخش روی خروجی جدید.".to_string(),
            );
        } else {
            self.state = PlayState::Paused;
            self.last_position = position;
            self.mark_dirty();
        }
    }

    /// Open + probe a track's decoder. Err(true) = file missing /
    /// not a regular file, Err(false) = undecodable. Shared by
    /// `start_track_at` and the next-track preload.
    fn open_decoder(path: &SharedPath) -> Result<(Decoder<BufReader<File>>, f64), bool> {
        // Only regular files: opening a FIFO/device (a library path
        // replaced since import, a hand-edited playlist entry) would
        // block the UI thread forever in File::open.
        // open_regular_file checks the opened handle (O_NONBLOCK on
        // Unix), so a path swapped for a FIFO after a stat cannot
        // block the open either.
        let file = storage::open_regular_file(path).map_err(|_| true)?;
        // Extension-hinted constructors: some containers (MP4/M4A) are not
        // reliably probed from content alone. catch_unwind because a corrupt
        // file must never crash the player through a decoder panic.
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let byte_len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Decoder::builder()
                .with_data(BufReader::new(file))
                .with_byte_len(byte_len)
                .with_hint(&extension)
                .build()
        }));
        match decoded {
            Ok(Ok(decoder)) => {
                let duration = decoder
                    .total_duration()
                    .map(|d| d.as_secs_f64())
                    .filter(|d| d.is_finite() && *d > 0.0 && *d <= 30.0 * 24.0 * 3600.0)
                    .unwrap_or(0.0);
                Ok((decoder, duration))
            }
            _ => Err(false),
        }
    }

    fn start_track_at(
        &mut self,
        path: &SharedPath,
        queue: Vec<SharedPath>,
        queue_pos: usize,
        autoplay: bool,
    ) -> bool {
        if !self.ensure_audio() {
            return false;
        }
        // Use the pre-opened decoder when it is for this file (the
        // normal auto-advance path): no open/probe latency in the
        // gap between tracks. A preload for anything else is stale
        // (queue changed under it) and is dropped.
        let preloaded = self
            .preloaded
            .take()
            .filter(|preloaded| preloaded.path == *path);
        self.preload_failed_for = None;
        let (decoder, duration) = match preloaded {
            Some(preloaded) => (preloaded.decoder, preloaded.duration),
            None => match Self::open_decoder(path) {
                Ok(opened) => opened,
                Err(missing) => {
                    self.message = if missing {
                        let file_name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        self.pick(
                            format!(
                                "Couldn't open {file_name}. It may have been moved or deleted."
                            ),
                            format!("بازکردن {file_name} ممکن نشد. شاید جابه‌جا یا حذف شده باشد."),
                        )
                    } else {
                        self.pick(
                            "Samava couldn't decode that file. It may be unsupported, corrupt, or DRM-protected. Try MP3, WAV, FLAC, OGG or M4A.".to_string(),
                            "ساماوا نتوانست آن فایل را رمزگشایی کند. شاید پشتیبانی نمی‌شود، خراب است یا محافظت DRM دارد. MP3، WAV، FLAC، OGG یا M4A را امتحان کن.".to_string(),
                        )
                    };
                    return false;
                }
            },
        };
        self.duration = duration;
        let sink = Sink::connect_new(self.stream.as_ref().expect("checked above").mixer());
        if let Some(old) = self.sink.take() {
            old.stop();
        }
        sink.set_volume(1.0); // master volume lives in the DSP chain
        if !autoplay {
            sink.pause();
        }
        sink.append(dsp::FxSource::with_recycle(
            decoder,
            self.params.clone(),
            Some(self.analysis_tx.clone()),
            Some(self.recycle_rx.clone()),
        ));
        if autoplay {
            sink.play();
            self.state = PlayState::Playing;
        } else {
            self.state = PlayState::Paused;
        }
        self.sink = Some(sink);
        self.track_started = Instant::now();
        // Canonical handle: when the caller passed a playlist/M3U
        // spelling of a library track, current/last-track share the
        // track's own allocation instead of keeping a second one
        // alive for the whole playback.
        let canonical = self
            .track_by_path(path)
            .map(|track| track.path.clone())
            .unwrap_or_else(|| path.clone());
        self.current = Some(canonical.clone());
        self.queue_pos = queue_pos.min(queue.len().saturating_sub(1));
        self.queue = queue;
        self.seek_drag = None;

        if self.duration > 0.0 {
            let duration = self.duration;
            // A duration the probe could not determine (some
            // containers) is still worth persisting once the track
            // is otherwise settled, so later launches show it
            // without playing the file first.
            let mut cache_worthy = false;
            if let Some(track) = self.track_by_path_mut(path) {
                cache_worthy = track.probed()
                    && track.mtime_ns != UNKNOWN_MTIME_NS
                    && track.duration.is_none();
                track.duration = Some(duration);
            }
            if cache_worthy {
                self.mark_cache_dirty();
            }
        }
        if autoplay {
            let name = self
                .track_by_path(path)
                .map(|t| format!("{} — {}", t.title, t.artist))
                .unwrap_or_else(|| self.tr(self.t().unknown_track));
            self.message = self.pick(
                format!("Playing locally · {name}"),
                format!("پخش محلی · {name}"),
            );
        }
        self.last_track = Some(canonical);
        self.mark_dirty();
        true
    }

    fn play_from_list(&mut self, first: &SharedPath, list: Vec<SharedPath>) -> bool {
        let queue = core::make_queue(&list, Some(first), self.shuffle);
        self.end_failures = 0;
        // Commit the new queue base only if playback actually started;
        // a corrupt/missing clicked file must not corrupt the queue of
        // the track that is still playing.
        if self.start_track_at(first, queue, 0, true) {
            self.queue_base = list;
            true
        } else {
            false
        }
    }

    /// Rebuild the play queue after toggling shuffle, keeping the current
    /// track playing and its position in the new order correct.
    fn rebuild_queue_for_shuffle(&mut self) {
        let Some(current) = self.current.clone() else {
            return;
        };
        if self.queue_base.is_empty() {
            self.queue_base = self.queue.clone();
        }
        if self.shuffle {
            // Current track stays, everything after it is shuffled.
            // Remove only ONE occurrence of the current track: a queue
            // containing it twice must keep its second copy (filtering
            // every copy silently shrank the queue on shuffle toggle).
            let mut removed_current = false;
            let mut rest: Vec<SharedPath> = self
                .queue_base
                .iter()
                .filter(|p| {
                    if !removed_current && *p == &current {
                        removed_current = true;
                        false
                    } else {
                        true
                    }
                })
                .cloned()
                .collect();
            core::shuffle_slice(&mut rest);
            self.queue = std::iter::once(current).chain(rest).collect();
            self.queue_pos = 0;
        } else if let Some(pos) = self.queue_base.iter().position(|p| p == &current) {
            self.queue = self.queue_base.clone();
            self.queue_pos = pos;
        } else if self.queue.is_empty() {
            // No base contains the playing track and the queue is
            // empty (defensive: every normal path keeps both): a
            // one-track queue beats marking some other track as
            // now playing / leaving Next with nothing to do.
            self.queue = vec![current];
            self.queue_pos = 0;
        }
        // Otherwise the base does not contain the current track:
        // keep the live queue/position rather than replacing them
        // with an order the playing track is not part of.
    }

    fn toggle_play(&mut self) {
        match self.state {
            PlayState::Playing => {
                if let Some(sink) = &self.sink {
                    sink.pause();
                }
                self.state = PlayState::Paused;
                self.last_position = self.params.position_seconds();
                self.mark_dirty();
            }
            PlayState::Paused => {
                if self.stream_error.load(Ordering::Relaxed) {
                    // Play pressed after the device died while paused:
                    // reopen the current output and resume in place.
                    self.recover_audio_stream(true);
                } else if let Some(sink) = &self.sink {
                    sink.play();
                    self.state = PlayState::Playing;
                    self.track_started = Instant::now();
                } else if let Some(current) = self.current.clone() {
                    // Exact queue position, not first occurrence: the
                    // same track may legitimately appear twice.
                    let queue = self.queue.clone();
                    let pos = self.queue_pos;
                    self.start_track_at(&current, queue, pos, true);
                }
            }
            PlayState::Stopped => {
                if let Some(current) = self.current.clone() {
                    let (queue, pos) = if self.queue.is_empty() {
                        (vec![current.clone()], 0)
                    } else {
                        (self.queue.clone(), self.queue_pos)
                    };
                    self.end_failures = 0;
                    self.start_track_at(&current, queue, pos, true);
                } else if let Some(&first) = self.filtered.first() {
                    let path = self.tracks[first].path.clone();
                    let list: Vec<SharedPath> = self
                        .filtered
                        .iter()
                        .map(|&i| self.tracks[i].path.clone())
                        .collect();
                    self.play_from_list(&path, list);
                } else {
                    self.message = self.pick(
                        "Add some music first.".to_string(),
                        "اول کمی موسیقی اضافه کن.".to_string(),
                    );
                }
            }
        }
    }

    fn move_track(&mut self, offset: isize) {
        if self.queue.is_empty() || self.current.is_none() {
            return;
        }
        // Conventional Previous: more than 3 s in, restart the track;
        // press again (now near the start) to go to the previous track.
        if offset < 0
            && core::previous_action(self.params.position_seconds())
                == core::PreviousAction::Restart
            && self.seek_to(0.0)
        {
            return;
        }
        // Seek unsupported/failed: fall through to the previous track
        // instead of trapping the user on this one forever.
        self.end_failures = 0;
        // Try candidates in order, skipping missing/undecodable files
        // instead of getting stuck on them. Rapid clicks are safe: each
        // start_track stops the previous sink and sets queue_pos exactly.
        for index in core::move_candidates(self.queue.len(), self.queue_pos, offset) {
            let path = self.queue[index].clone();
            let queue = self.queue.clone();
            if self.start_track_at(&path, queue, index, true) {
                return;
            }
        }
        // Every candidate failed, but start_track_at leaves the previous
        // sink untouched on failure: the current track is still playing
        // (or paused), so keep that state instead of claiming "stopped"
        // while audio continues. Keep start_track_at's specific reason
        // (missing file / undecodable / no output device) instead of
        // overwriting it with a generic "couldn't play".
    }

    /// Seek within the current track. Returns false when the seek did
    /// not happen (unsupported decoder, no track), so callers like
    /// Previous-restart can fall back instead of assuming success.
    fn seek_to(&mut self, seconds: f64) -> bool {
        // NaN/infinity/huge restored positions must never reach
        // Duration::from_secs_f64 (which panics on them).
        let seconds = core::seek_target(seconds, self.duration);
        // Finished/stopped (sink exhausted) or no sink: scrubbing back
        // must reload the track paused at the target, not silently do
        // nothing while Play later restarts from 0.
        if self.state == PlayState::Stopped || self.sink.is_none() {
            let Some(current) = self.current.clone() else {
                return false;
            };
            if self.duration > 0.0 && seconds >= self.duration {
                return false;
            }
            let (queue, pos) = if self.queue.is_empty() {
                (vec![current.clone()], 0)
            } else {
                (self.queue.clone(), self.queue_pos)
            };
            if !self.start_track_at(&current, queue, pos, false) {
                return false;
            }
            if seconds <= 0.0 {
                self.last_position = 0.0;
                return true;
            }
            // Fall through: the fresh paused sink seeks normally.
        }
        if let Some(sink) = &self.sink {
            let seek_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                sink.try_seek(Duration::from_secs_f64(seconds))
            }));
            match seek_result.unwrap_or(Err(rodio::source::SeekError::NotSupported {
                underlying_source: "seek panicked in decoder",
            })) {
                Ok(()) => {
                    self.last_position = seconds;
                    self.mark_dirty();
                    true
                }
                Err(_) => {
                    self.message = self.pick(
                        "Seeking isn't supported for this file.".to_string(),
                        "جابه‌جایی در این فایل پشتیبانی نمی‌شود.".to_string(),
                    );
                    false
                }
            }
        } else {
            false
        }
    }

    fn handle_track_ended(&mut self) {
        // Guard against undecodable files (decoder opens but yields ~no
        // samples) spinning forever, e.g. repeat-one on a broken file.
        // A legitimately short track reports a real position/duration,
        // so it must not count as a failure or repeat-one would stop
        // after a few repeats of a <1 s track.
        let position = self.params.position_seconds();
        let yielded_audio =
            position > 0.05 || (self.duration > 0.0 && position > self.duration * 0.25);
        if self.track_started.elapsed() < Duration::from_millis(800) && !yielded_audio {
            self.end_failures += 1;
            if self.end_failures > self.queue.len().max(1) {
                self.state = PlayState::Stopped;
                self.message = self.pick(
                    "Couldn't play those files.".to_string(),
                    "پخش آن فایل‌ها ممکن نشد.".to_string(),
                );
                return;
            }
        } else {
            self.end_failures = 0;
        }
        // A failed repeat/advance must not be reported as a natural
        // finish below: start_track_at already set the specific reason.
        let mut attempted = false;
        if self.repeat {
            if let Some(current) = self.current.clone() {
                let queue = self.queue.clone();
                let pos = self.queue_pos;
                attempted = true;
                if self.start_track_at(&current, queue, pos, true) {
                    return;
                }
                // Repeat target vanished/broke: fall through to advancing
                // instead of retrying it every frame forever.
            }
        }
        let mut next_index = core::auto_advance_index(self.queue.len(), self.queue_pos);
        let mut advanced = false;
        while let Some(index) = next_index {
            let next = self.queue[index].clone();
            let queue = self.queue.clone();
            attempted = true;
            if self.start_track_at(&next, queue, index, true) {
                advanced = true;
                break;
            }
            // Skip files that vanished / won't decode.
            next_index = core::auto_advance_index(self.queue.len(), index);
        }
        if advanced {
            return;
        }
        {
            self.state = PlayState::Stopped;
            if !attempted {
                self.message =
                    self.pick("Finished playing.".to_string(), "پخش تمام شد.".to_string());
            }
            self.last_position = 0.0;
            self.mark_dirty();
        }
    }

    /// Pre-open the next track's decoder once the current track is
    /// within ~20 s of its (known) end, so auto-advance does no
    /// file open / container probe in the gap. This is not sample-
    /// exact gapless (that would need appending the next source to
    /// the same sink and tracking the transition in the audio
    /// path, which would complicate seek/position/repeat); with
    /// the tightened end-of-track repaint (core::end_repaint_delay_ms)
    /// the remaining gap is sink setup + first decoder frames.
    /// Unknown-duration tracks are not preloaded: there is no
    /// reliable "near the end" moment to do the probe.
    fn maybe_preload_next(&mut self) {
        if self.state != PlayState::Playing || self.current.is_none() {
            return;
        }
        let Some(next_pos) = core::next_queue_index(self.queue.len(), self.queue_pos, self.repeat)
        else {
            self.preloaded = None;
            self.preload_failed_for = None;
            return;
        };
        let next_path = self.queue[next_pos].clone();
        if let Some(preloaded) = &self.preloaded {
            if preloaded.queue_pos == next_pos && preloaded.path == next_path {
                return; // already armed for exactly this transition
            }
            // Queue/shuffle/repeat changed under the preload: stale.
            self.preloaded = None;
        }
        if self.preload_failed_for.as_ref() == Some(&(next_pos, next_path.clone())) {
            return; // known-bad next file; transition will skip it
        }
        if self.duration <= 0.0 || self.duration - self.params.position_seconds() > 20.0 {
            return;
        }
        match Self::open_decoder(&next_path) {
            Ok((decoder, duration)) => {
                self.preloaded = Some(PreloadedTrack {
                    queue_pos: next_pos,
                    path: next_path,
                    decoder,
                    duration,
                });
            }
            Err(_) => {
                self.preload_failed_for = Some((next_pos, next_path));
            }
        }
    }

    /// Media-key / OS-session Stop: halt and rewind (Play restarts
    /// the track).
    fn stop_playback(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self.state = PlayState::Stopped;
        self.last_position = 0.0;
        self.mark_dirty();
    }

    // --- OS media session (SMTC / MPRIS) ---

    /// Explicit Play (OS session): a no-op while already playing,
    /// unlike the toggle used by the in-app button / media key.
    fn play_explicit(&mut self) {
        if self.state != PlayState::Playing {
            self.toggle_play();
        }
    }

    /// Explicit Pause (OS session): a no-op unless playing.
    fn pause_explicit(&mut self) {
        if self.state == PlayState::Playing {
            self.toggle_play();
        }
    }

    /// Set shuffle from the OS session, keeping the mutual
    /// exclusion with Repeat and the queue rebuild the UI toggle
    /// does (see the Sound Studio / now-playing toggles).
    fn set_shuffle(&mut self, shuffle: bool) {
        if self.shuffle == shuffle {
            return;
        }
        self.shuffle = shuffle;
        if self.shuffle {
            self.repeat = false;
        }
        self.rebuild_queue_for_shuffle();
        self.mark_dirty();
    }

    /// Set repeat-one from the OS session (mutually exclusive with
    /// Shuffle, same as the UI toggle).
    fn set_repeat(&mut self, repeat: bool) {
        if self.repeat == repeat {
            return;
        }
        self.repeat = repeat;
        if self.repeat && self.shuffle {
            self.shuffle = false;
            self.rebuild_queue_for_shuffle();
        }
        self.mark_dirty();
    }

    /// Snapshot for the OS media session. Title/artist/album come
    /// from the library entry (tags once probed, filename guess
    /// before that), so the OS display matches the in-app one.
    fn media_state(&self) -> media_session::MediaState {
        use media_session::PlaybackStatus;
        let track = self
            .current
            .as_ref()
            .and_then(|path| self.track_by_path(path));
        media_session::MediaState {
            track_key: self
                .current
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            title: track.map(|t| t.title.to_string()).unwrap_or_default(),
            artist: track.map(|t| t.artist.to_string()).unwrap_or_default(),
            album: track.map(|t| t.album.to_string()).unwrap_or_default(),
            status: match self.state {
                PlayState::Playing => PlaybackStatus::Playing,
                PlayState::Paused => PlaybackStatus::Paused,
                PlayState::Stopped => PlaybackStatus::Stopped,
            },
            position_secs: if self.current.is_some() {
                self.params.position_seconds()
            } else {
                0.0
            },
            duration_secs: self.duration,
            can_play: self.current.is_some() || !self.filtered.is_empty(),
            can_pause: self.state == PlayState::Playing,
            // Next/Previous wrap around the queue (move_candidates),
            // so they work whenever a track is loaded.
            can_next: self.current.is_some() && !self.queue.is_empty(),
            can_previous: self.current.is_some() && !self.queue.is_empty(),
            can_seek: self.current.is_some() && self.duration > 0.0,
            volume: self.volume as f64 / 100.0,
            shuffle: self.shuffle,
            repeat: self.repeat,
        }
    }

    /// Apply OS media-session commands drained this frame.
    fn handle_media_commands(&mut self, ctx: &egui::Context) {
        let mut commands = Vec::new();
        self.media_session.drain_commands(&mut commands);
        for command in commands {
            use media_session::MediaCommand;
            match command {
                MediaCommand::Play => self.play_explicit(),
                MediaCommand::Pause => self.pause_explicit(),
                MediaCommand::PlayPause => self.toggle_play(),
                MediaCommand::Stop => self.stop_playback(),
                MediaCommand::Next => self.move_track(1),
                MediaCommand::Previous => self.move_track(-1),
                MediaCommand::SeekTo(seconds) => {
                    self.seek_to(seconds);
                }
                MediaCommand::SeekBy(delta) => {
                    let target = self.params.position_seconds() + delta;
                    // MPRIS Seek semantics: seeking past the end
                    // moves to the next track.
                    if self.duration > 0.0 && target >= self.duration {
                        self.move_track(1);
                    } else {
                        self.seek_to(target.max(0.0));
                    }
                }
                MediaCommand::SetVolume(volume) => {
                    self.set_volume((volume.clamp(0.0, 1.0) * 100.0).round() as u32);
                }
                MediaCommand::SetShuffle(shuffle) => self.set_shuffle(shuffle),
                MediaCommand::SetRepeat(repeat) => self.set_repeat(repeat),
                MediaCommand::Raise => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                MediaCommand::Quit => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    // --- Playlists ---

    fn make_playlist_id() -> String {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        format!("p{millis:x}{:x}", core::random_u32())
    }

    fn create_playlist(&mut self, name: &str) -> String {
        // Stored names stay in logical order (display shaping happens
        // at draw time), so the default uses the unshaped string —
        // `tr()` would persist Persian presentation forms.
        let name = playlist_name_or_default(name, self.t().playlist_default, self.playlists.len());
        // Rapid creation in the same millisecond must never reuse an
        // id (open/delete/rename would act on both playlists).
        let mut id = Self::make_playlist_id();
        while self.playlists.iter().any(|p| p.id == id) {
            id = Self::make_playlist_id();
        }
        self.playlists.insert(
            0,
            Playlist {
                id: id.clone(),
                name,
                tracks: Vec::new(),
            },
        );
        // Open the new playlist right away so it is obvious where it lives
        // and that it can be selected/opened again later.
        self.open_playlist = Some(id.clone());
        self.mark_dirty();
        id
    }

    /// Open the rename dialog for a playlist (draft = current name).
    fn open_rename_playlist(&mut self, playlist_id: &str) {
        if let Some(playlist) = self.playlists.iter().find(|p| p.id == playlist_id) {
            self.rename_dialog = Some(RenameDialog {
                playlist_id: playlist.id.clone(),
                draft: playlist.name.clone(),
                focus_pending: true,
            });
        }
    }

    /// Apply a rename (see apply_playlist_rename). Returns true when
    /// the name actually changed.
    fn rename_playlist(&mut self, playlist_id: &str, name: &str) -> bool {
        if !apply_playlist_rename(&mut self.playlists, playlist_id, name) {
            return false;
        }
        let name = self
            .playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        self.message = self.pick(
            format!("Playlist renamed to \"{name}\"."),
            format!("نام لیست پخش به «{name}» تغییر کرد."),
        );
        self.mark_dirty();
        true
    }

    fn add_paths_to_playlist(&mut self, playlist_id: &str, paths: &[SharedPath]) {
        let snapshots: Vec<SavedTrack> = paths
            .iter()
            .filter(|path| {
                // Raw segment check: normalization would turn
                // "/music/." into the directory "/music" itself.
                !matches!(
                    path.to_string_lossy()
                        .trim_end_matches(['/', '\\'])
                        .rsplit(['/', '\\'])
                        .next(),
                    Some("." | "..")
                )
            })
            .map(|path| path.normalized())
            // Directory/root/dot paths are never tracks (an M3U entry
            // like "." resolves to the playlist's folder).
            .filter(|path| {
                path.file_name().is_some()
                    && !matches!(
                        path.components().next_back(),
                        Some(std::path::Component::CurDir | std::path::Component::ParentDir)
                    )
            })
            .map(|path| {
                // A library track contributes its own shared handles
                // (canonical spelling included — a case-variant input
                // on Windows/macOS must not fork the playlist entry
                // away from the track). Only a track the library does
                // not have yet gets filename-guess labels.
                if let Some(track) = self.track_by_path(&path) {
                    return SavedTrack {
                        path: track.path.clone(),
                        title: track.title.clone(),
                        artist: track.artist.clone(),
                    };
                }
                let stem = path
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let (artist, title) = core::split_artist_title(&stem);
                SavedTrack {
                    path,
                    title: shared_label(title),
                    artist: shared_label(artist),
                }
            })
            .collect();
        // Live-queue sync candidate (core::sync_queue_after_playlist_add):
        // only while something plays and the queue base is exactly
        // this playlist's existing tracks. The length pre-check
        // keeps M3U import and unrelated adds from stat-ing the
        // whole playlist just to rule the sync out.
        let sync_existing_before: Option<Vec<SharedPath>> =
            if self.current.is_some() && !self.queue.is_empty() && !self.queue_base.is_empty() {
                self.playlists
                    .iter()
                    .find(|p| p.id == playlist_id)
                    .filter(|p| self.queue_base.len() <= p.tracks.len())
                    .map(|p| self.playlist_existing_paths(p))
                    .filter(|existing| existing == &self.queue_base)
            } else {
                None
            };
        if let Some(playlist) = self.playlists.iter_mut().find(|p| p.id == playlist_id) {
            let existing: Vec<SharedPath> =
                playlist.tracks.iter().map(|t| t.path.clone()).collect();
            let wanted: Vec<SharedPath> = existing
                .iter()
                .cloned()
                .chain(snapshots.iter().map(|t| t.path.clone()))
                .collect();
            let reconciled = core::reconcile_track_ids(&existing, &wanted);
            let mut by_path: HashMap<SharedPath, SavedTrack> = playlist
                .tracks
                .drain(..)
                .map(|t| (t.path.clone(), t))
                .collect();
            for snap in snapshots {
                // Re-adding a track already in the playlist must not
                // overwrite its saved (tag/EXTINF) title/artist with a
                // fresh filename guess.
                by_path.entry(snap.path.clone()).or_insert(snap);
            }
            playlist.tracks = reconciled
                .into_iter()
                .filter_map(|p| by_path.remove(&p))
                .collect();
            let count = playlist.tracks.len();
            let name = playlist.name.clone();
            self.message = self.pick(
                format!(
                    "Saved {count} track{} in {name}.",
                    if count == 1 { "" } else { "s" }
                ),
                format!("{count} آهنگ در {name} ذخیره شد."),
            );
            self.mark_dirty();
        } else {
            // The add dialog is not modal: its target playlist can
            // be deleted behind it. Say so instead of silently
            // dropping the picked tracks.
            self.message = self.pick(
                "That playlist no longer exists.".to_string(),
                "آن لیست پخش دیگر وجود ندارد.".to_string(),
            );
        }
        if let Some(existing_before) = sync_existing_before {
            let added: Vec<SharedPath> = self
                .playlists
                .iter()
                .find(|p| p.id == playlist_id)
                .map(|p| {
                    self.playlist_existing_paths(p)
                        .into_iter()
                        .filter(|path| !existing_before.contains(path))
                        .collect()
                })
                .unwrap_or_default();
            // Added tracks join "up next" instead of only appearing
            // the next time the playlist is played from scratch.
            if core::sync_queue_after_playlist_add(
                &mut self.queue,
                &mut self.queue_base,
                &existing_before,
                &added,
                self.current.is_some(),
            ) {
                self.mark_dirty();
            }
        }
    }

    fn playlist_existing_paths(&self, playlist: &Playlist) -> Vec<SharedPath> {
        playlist
            .tracks
            .iter()
            .map(|t| t.path.normalized())
            .filter(|p| p.is_file())
            .collect()
    }

    /// Move a playlist track one place up/down (persisted via
    /// mark_dirty). If the live queue / queue base is exactly this
    /// playlist's existing tracks in order (the Play-button case),
    /// the same swap is applied there so "up next" follows the new
    /// order and queue_pos keeps pointing at the playing track.
    /// Any other queue (shuffled, rotated to a clicked track, from
    /// the library) is left alone: reordering a playlist must never
    /// disturb what is playing.
    fn move_in_playlist(&mut self, playlist_id: &str, index: usize, delta: isize) {
        let Some(playlist) = self.playlists.iter().find(|p| p.id == playlist_id) else {
            return;
        };
        // Positions of the two swapped tracks among existing files;
        // a missing file is not in any queue, so no sync is needed.
        let existing_before = self.playlist_existing_paths(playlist);
        let existing_index = |playlist_index: usize| -> Option<usize> {
            playlist
                .tracks
                .get(playlist_index)
                .filter(|track| track.path.is_file())
                .map(|_| {
                    playlist.tracks[..playlist_index]
                        .iter()
                        .filter(|track| track.path.is_file())
                        .count()
                })
        };
        let target = index.checked_add_signed(delta);
        let sync = match (existing_index(index), target.and_then(existing_index)) {
            (Some(a), Some(b)) => Some((a, b)),
            _ => None,
        };
        let Some(playlist) = self.playlists.iter_mut().find(|p| p.id == playlist_id) else {
            return;
        };
        if core::move_item(&mut playlist.tracks, index, delta).is_none() {
            return;
        }
        if let Some((a, b)) = sync {
            if self.queue_base == existing_before {
                self.queue_base.swap(a, b);
            }
            if self.queue == existing_before {
                self.queue.swap(a, b);
                if self.queue_pos == a {
                    self.queue_pos = b;
                } else if self.queue_pos == b {
                    self.queue_pos = a;
                }
            }
        }
        self.mark_dirty();
    }

    /// Remove one track from a playlist, keeping the live queue in
    /// step when this playlist is the one playing (see
    /// core::sync_queue_after_playlist_remove): a removed upcoming
    /// track must not still play from "up next", exactly as
    /// reordering already follows the new order. Removing the
    /// playing track itself never disturbs playback.
    fn remove_from_playlist(&mut self, playlist_id: &str, index: usize) {
        let Some(playlist) = self.playlists.iter().find(|p| p.id == playlist_id) else {
            return;
        };
        let Some(removed) = playlist.tracks.get(index).map(|t| t.path.clone()) else {
            return;
        };
        // Same length pre-check as add: only stat the playlist when
        // the queue base could be its existing tracks.
        let sync = if self.current.is_some()
            && !self.queue.is_empty()
            && self.queue_base.len() <= playlist.tracks.len()
        {
            let existing_before = self.playlist_existing_paths(playlist);
            // Position among existing files; a missing file is in no
            // queue, so there is nothing to sync.
            let existing_index = playlist
                .tracks
                .get(index)
                .filter(|track| track.path.is_file())
                .map(|_| {
                    playlist.tracks[..index]
                        .iter()
                        .filter(|track| track.path.is_file())
                        .count()
                });
            existing_index.map(|i| (existing_before, i))
        } else {
            None
        };
        let Some(playlist) = self.playlists.iter_mut().find(|p| p.id == playlist_id) else {
            return;
        };
        if index >= playlist.tracks.len() {
            return;
        }
        playlist.tracks.remove(index);
        if let Some((existing_before, existing_index)) = sync {
            let removed_existing = removed.normalized();
            core::sync_queue_after_playlist_remove(
                &mut self.queue,
                &mut self.queue_pos,
                &mut self.queue_base,
                &existing_before,
                existing_index,
                &removed_existing,
                self.current.as_ref(),
            );
        }
        self.mark_dirty();
    }

    fn play_playlist(&mut self, playlist_id: &str, shuffle: bool) {
        let Some(playlist) = self.playlists.iter().find(|p| p.id == playlist_id).cloned() else {
            return;
        };
        if playlist.tracks.is_empty() {
            self.message = self.pick(
                "This playlist is empty. Add music to it.".to_string(),
                "این لیست پخش خالی است. به آن موسیقی اضافه کن.".to_string(),
            );
            return;
        }
        let paths = self.playlist_existing_paths(&playlist);
        if paths.is_empty() {
            self.message = self.pick(
                "This playlist's files couldn't be found on this device.".to_string(),
                "فایل‌های این لیست پخش روی این دستگاه پیدا نشدند.".to_string(),
            );
            return;
        }
        self.import_paths(paths.clone(), false);
        let first = paths[0].clone();
        let queue = core::make_queue(&paths, Some(&first), shuffle || self.shuffle);
        self.end_failures = 0;
        // Skip missing/corrupt entries at the head of the playlist instead
        // of giving up on the whole playlist.
        for (index, path) in queue.iter().enumerate() {
            if self.start_track_at(path, queue.clone(), index, true) {
                self.queue_base = paths;
                if shuffle {
                    // The playlist Shuffle button enables shuffle mode
                    // (mutually exclusive with repeat), like the toggle.
                    self.shuffle = true;
                    self.repeat = false;
                    self.mark_dirty();
                }
                return;
            }
        }
        // Keep start_track_at's specific reason (missing file /
        // undecodable / no output device), not a generic failure.
    }

    fn export_playlist_m3u(&mut self, playlist_id: &str) {
        let Some(playlist) = self.playlists.iter().find(|p| p.id == playlist_id).cloned() else {
            return;
        };
        let picked = rfd::FileDialog::new()
            .set_title(self.t().export)
            .set_file_name(format!("{}.m3u8", sanitize_export_name(&playlist.name)))
            .add_filter("M3U", &["m3u8", "m3u"])
            .save_file();
        let Some(path) = picked else { return };
        // Real EXTINF durations from the library (path-index lookup per
        // track); -1 only when the duration is genuinely unknown.
        let text = format_m3u_export(&playlist, &|track_path| {
            self.track_by_path(track_path).and_then(|t| t.duration)
        });
        match std::fs::write(&path, text) {
            Ok(()) => {
                self.message = self.pick(
                    format!("Exported \"{}\" as M3U.", playlist.name),
                    format!("«{}» به‌صورت M3U خروجی گرفته شد.", playlist.name),
                )
            }
            Err(e) => {
                self.message = self.pick(
                    format!("Couldn't export playlist: {e}"),
                    format!("خروجی‌گرفتن از لیست پخش ممکن نشد: {e}"),
                )
            }
        }
    }

    fn import_playlist_m3u(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title(self.t().import_m3u)
            .add_filter("M3U", &["m3u8", "m3u"])
            .pick_file();
        let Some(path) = picked else { return };
        // Bound the read itself: a playlist is text, never tens of
        // megabytes, and a FIFO/device/growing file must not hang or
        // OOM the UI thread (see read_m3u_file).
        let (bytes, too_large) = match read_m3u_file(&path) {
            Ok(bytes) => (Some(bytes), false),
            Err(too_large) => (None, too_large),
        };
        let Some(bytes) = bytes else {
            self.message = if too_large {
                self.pick(
                    "That playlist file is too large to import.".to_string(),
                    "آن فایل لیست پخش برای واردکردن بیش از حد بزرگ است.".to_string(),
                )
            } else {
                self.pick(
                    "Couldn't read that playlist file.".to_string(),
                    "خواندن آن فایل لیست پخش ممکن نشد.".to_string(),
                )
            };
            return;
        };
        let text = decode_playlist_bytes(&bytes);
        let base = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let parsed = parse_m3u(&text, &base);
        let entries = parsed.entries;
        if entries.is_empty() {
            self.message = self.pick(
                "No tracks found in that playlist file.".to_string(),
                "در آن فایل لیست پخش آهنگی پیدا نشد.".to_string(),
            );
            return;
        }
        let name = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.t().imported_playlist.to_string());
        let id = self.create_playlist(&name);
        // From here on entries are shared handles: the playlist, the
        // async import and the library tracks built from it all
        // reference the same allocation per path.
        let entries: Vec<(SharedPath, Option<String>)> = entries
            .into_iter()
            .map(|(entry, title)| (SharedPath::from_path_buf(entry), title))
            .collect();
        let paths: Vec<SharedPath> = entries.iter().map(|(p, _)| p.clone()).collect();
        self.add_paths_to_playlist(&id, &paths);
        // Keep EXTINF titles for tracks not already in the library
        // (missing files, or files the async import below has not
        // reached yet; embedded tags overwrite them once probed).
        // One pass with a path->title map, not a scan/stat per entry.
        let titles: HashMap<&SharedPath, &str> = entries
            .iter()
            .filter_map(|(entry_path, title)| title.as_deref().map(|title| (entry_path, title)))
            .collect();
        if let Some(playlist) = self.playlists.iter_mut().find(|p| p.id == id) {
            for saved in playlist.tracks.iter_mut() {
                if self.track_index.contains_key(&saved.path) {
                    continue;
                }
                if let Some(title) = titles.get(&saved.path) {
                    let (artist, song) = apply_extinf_labels(&saved.artist, title);
                    saved.artist = shared_label(artist);
                    saved.title = shared_label(song);
                }
            }
        }
        // Library insertion streams in async; the playlist itself is
        // already complete and playable.
        self.start_import(paths, false, false);
        self.mark_dirty();
        let imported = self
            .playlists
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.tracks.len())
            .unwrap_or(0);
        self.message = if parsed.truncated {
            self.pick(
                format!(
                    "Imported playlist \"{name}\" ({imported} track{}; the file was truncated at the import limit).",
                    if imported == 1 { "" } else { "s" }
                ),
                format!(
                    "لیست پخش «{name}» وارد شد ({imported} آهنگ؛ فایل در حد مجاز واردکردن بریده شد)."
                ),
            )
        } else {
            self.pick(
                format!(
                    "Imported playlist \"{name}\" ({imported} track{}).",
                    if imported == 1 { "" } else { "s" }
                ),
                format!("لیست پخش «{name}» وارد شد ({imported} آهنگ)."),
            )
        };
    }

    fn apply_action(&mut self, action: Action) {
        match action {
            Action::PlayTrack(path) => {
                let list: Vec<SharedPath> = self
                    .filtered
                    .iter()
                    .map(|&i| self.tracks[i].path.clone())
                    .collect();
                let list = if list.contains(&path) {
                    list
                } else {
                    vec![path.clone()]
                };
                self.play_from_list(&path, list);
            }
            Action::ToggleFavorite(path) => {
                if !self.favorites.remove(&path) {
                    self.favorites.insert(path);
                }
                if self.filter_mode == FilterMode::Favorites {
                    self.filter_dirty = true;
                }
                self.mark_dirty();
            }
            Action::AddToPlaylist(paths) => {
                self.add_dialog = Some(AddDialog {
                    track_paths: paths,
                    new_name: String::new(),
                    target_playlist: None,
                    picked: HashSet::new(),
                });
            }
            Action::RemoveTrack(path) => {
                self.tracks.retain(|t| t.path != path);
                // A re-import of this path may be a different file;
                // its art (or lack of it) must be probed afresh.
                self.cover_cache.remove(&path);
                self.rebuild_track_index();
                self.selected.remove(&path);
                // No point probing a track that just left the library.
                self.pending_duration.retain(|p| p != &path);
                // A removed track must not keep playing from the queue
                // (or be persisted in the restored queue context). The
                // currently playing track keeps its queue untouched.
                if self.current.as_ref() != Some(&path) {
                    // Shift queue_pos by removals before it, preserving
                    // the exact copy when the current track appears
                    // twice (position() would jump to the first copy).
                    let removed_before = self.queue[..self.queue_pos.min(self.queue.len())]
                        .iter()
                        .filter(|p| *p == &path)
                        .count();
                    self.queue.retain(|p| p != &path);
                    self.queue_base.retain(|p| p != &path);
                    self.queue_pos = self
                        .queue_pos
                        .saturating_sub(removed_before)
                        .min(self.queue.len().saturating_sub(1));
                    if self.current.is_none() {
                        self.queue_pos = 0;
                    }
                    self.mark_dirty();
                }
                if let Some(context) = &mut self.restore_context {
                    let removed_before = context.queue[..context.pos.min(context.queue.len())]
                        .iter()
                        .filter(|p| *p == &path)
                        .count();
                    context.queue.retain(|p| p != &path);
                    context.base.retain(|p| p != &path);
                    context.pos = context
                        .pos
                        .saturating_sub(removed_before)
                        .min(context.queue.len().saturating_sub(1));
                }
                self.filter_dirty = true;
                self.message = self.pick(
                    "Removed from library (the file itself is untouched).".to_string(),
                    "از کتابخانه حذف شد (خود فایل دست نخورده است).".to_string(),
                );
            }
            Action::PlayPlaylist(id, shuffle) => self.play_playlist(&id, shuffle),
            Action::DeletePlaylist(id) => {
                let confirmed = matches!(
                    &self.delete_confirm,
                    Some((armed, at)) if armed == &id && at.elapsed() < Duration::from_secs(10)
                );
                if confirmed {
                    self.playlists.retain(|p| p.id != id);
                    if self.open_playlist.as_deref() == Some(id.as_str()) {
                        self.open_playlist = None;
                    }
                    if self.rename_dialog.as_ref().map(|d| d.playlist_id.as_str())
                        == Some(id.as_str())
                    {
                        self.rename_dialog = None;
                    }
                    self.delete_confirm = None;
                    self.message = self.pick(
                        "Playlist deleted.".to_string(),
                        "لیست پخش حذف شد.".to_string(),
                    );
                    self.mark_dirty();
                } else {
                    self.delete_confirm = Some((id, Instant::now()));
                    self.message = self.pick(
                        "Click Delete again to confirm.".to_string(),
                        "برای تأیید دوباره روی حذف کلیک کن.".to_string(),
                    );
                }
            }
            Action::RemoveFromPlaylist(id, index) => {
                self.remove_from_playlist(&id, index);
            }
            Action::MoveInPlaylist(id, index, delta) => {
                self.move_in_playlist(&id, index, delta);
            }
            Action::PlayPlaylistTrack(id, path) => {
                let Some(playlist) = self.playlists.iter().find(|p| p.id == id).cloned() else {
                    return;
                };
                let paths = self.playlist_existing_paths(&playlist);
                self.import_paths(paths.clone(), false);
                self.play_from_list(&path, paths);
            }
            Action::ExportPlaylist(id) => self.export_playlist_m3u(&id),
            Action::RenamePlaylist(id) => self.open_rename_playlist(&id),
            Action::AddMusicToPlaylist(id) => {
                self.add_dialog = Some(AddDialog {
                    track_paths: Vec::new(),
                    new_name: String::new(),
                    target_playlist: Some(id),
                    picked: HashSet::new(),
                });
            }
        }
    }

    // --- Per-frame housekeeping ---

    /// Drain opens forwarded from second launches (bounded per frame;
    /// the wake callback in `new` guarantees a frame happens). An
    /// empty forward is a plain relaunch: raise the window only.
    /// Raising is best-effort — Wayland compositors may flash the
    /// taskbar entry instead of granting focus.
    fn drain_forwarded_opens(&mut self, ctx: &egui::Context) {
        let mut pending: Vec<Vec<PathBuf>> = Vec::new();
        if let Some(instance) = &self.instance {
            while pending.len() < 8 {
                match instance.forwarded.try_recv() {
                    Ok(forwarded) => pending.push(forwarded.paths),
                    Err(_) => break,
                }
            }
        }
        if pending.len() >= 8 {
            // Budget exhausted: more forwards may be queued behind
            // these, and their wake callbacks already coalesced
            // into this frame — without another repaint they would
            // sit unplayed until unrelated UI activity.
            ctx.request_repaint();
        }
        for paths in pending {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            if paths.is_empty() {
                continue;
            }
            let open = expand_open_paths(&paths);
            if open.is_empty() {
                self.message = self.pick(
                    "No playable tracks were found in that selection.".to_string(),
                    "در آن انتخاب آهنگ قابل پخشی پیدا نشد.".to_string(),
                );
            } else {
                self.start_import_inner(open, false, false, true, true);
            }
        }
    }

    fn tick(&mut self, ctx: &egui::Context) {
        // Persist UI zoom (Ctrl/Cmd +/−/0) so a larger text size
        // survives restart, clamped to the usable range.
        let zoom = ctx
            .zoom_factor()
            .clamp(storage::UI_ZOOM_MIN, storage::UI_ZOOM_MAX);
        if (zoom - ctx.zoom_factor()).abs() > f32::EPSILON {
            ctx.set_zoom_factor(zoom);
        }
        if (zoom - self.ui_zoom).abs() > 0.001 {
            self.ui_zoom = zoom;
            self.mark_dirty();
        }
        // Minimum window size, corrected for the actual monitor and
        // zoom: the builder's fixed 980x640 (egui points) is larger
        // than the whole screen on a small/high-DPI display (1366x768
        // at 150% scaling is 910x512 logical), and at a saved 200%
        // zoom it would demand a 1960-logical-pixel-wide window.
        // `min_inner_size_points` caps it to the monitor and keeps
        // the physical minimum stable across zoom changes; the
        // layout already narrows below 980 points (side_column_width).
        let min_inner = min_inner_size_points(ctx.input(|i| i.viewport().monitor_size), zoom);
        if self
            .last_min_inner_size
            .map(|last| (last - min_inner).length() > 0.5)
            .unwrap_or(true)
        {
            self.last_min_inner_size = Some(min_inner);
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min_inner));
        }
        // Opens forwarded from a second launch (single_instance.rs):
        // raise the window and play them, exactly as if the files had
        // been handed to this process on its command line.
        self.drain_forwarded_opens(ctx);
        // OS media-session commands (media keys / flyout / playerctl
        // while backgrounded) land before anything else this frame.
        self.handle_media_commands(ctx);
        // Expire an armed delete confirmation so its label reverts.
        if let Some((_, at)) = &self.delete_confirm {
            // Wake when the window actually expires: scheduling a
            // fresh 10 s on every frame let any interaction push
            // the revert wake out, so the armed "Delete?" label
            // outlived its 10 s window until some later frame.
            let remaining = Duration::from_secs(10).saturating_sub(at.elapsed());
            if remaining.is_zero() {
                self.delete_confirm = None;
            } else {
                ctx.request_repaint_after(remaining);
            }
        }
        // Fresh missing-file counts from the background sweep.
        self.drain_missing_counts();
        // Cover art results: upload at most a few textures per frame
        // (each <= 256x256, so this is cheap) and repaint if the
        // playing track's art just landed.
        let mut covers_drained = 0usize;
        for _ in 0..4 {
            let (path, image) = match self.cover_rx.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // Worker gone: pending entries would otherwise
                    // block ensure_cover from ever retrying.
                    self.cover_pending.clear();
                    break;
                }
            };
            covers_drained += 1;
            self.cover_pending.remove(&path);
            let cached = image.map(|image| CachedCover {
                texture: ctx.load_texture(
                    format!("cover-{}", path.to_string_lossy()),
                    egui::ColorImage::from_rgba_unmultiplied(
                        [image.width as usize, image.height as usize],
                        &image.rgba,
                    ),
                    egui::TextureOptions::LINEAR,
                ),
                average_rgb: image.average_rgb,
                size: [image.width, image.height],
            });
            let is_current = self.current.as_ref() == Some(&path);
            self.cover_cache.insert(path, cached);
            if is_current {
                ctx.request_repaint();
            }
        }
        if covers_drained >= 4 {
            // More results may be queued (their worker wakes
            // coalesced into this frame); while paused/idle nothing
            // else would draw the frame that drains them, and the
            // playing track's art could sit in the channel behind
            // the pending set indefinitely.
            ctx.request_repaint();
        }
        // No polling repaint while art is in flight: the cover
        // worker wakes the UI itself when a result lands, even
        // while paused/idle.
        // Drag & drop files / folders anywhere on the window. Async:
        // dropping a huge folder must not freeze the UI.
        if ctx.input(|i| !i.raw.dropped_files.is_empty()) {
            let dropped: Vec<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect()
            });
            if !dropped.is_empty() {
                // A dropped .m3u/.m3u8 expands to its entries, like
                // a command-line open — not imported as a (silent,
                // undecodable) track itself.
                self.start_import(expand_open_paths(&dropped), true, false);
            }
        }
        self.drain_import_events(ctx);

        if self.filter_dirty {
            self.rebuild_filtered();
        }

        // If the open playlist was deleted elsewhere, fall back to library.
        if let Some(open) = &self.open_playlist {
            if !self.playlists.iter().any(|p| &p.id == open) {
                self.open_playlist = None;
            }
        }
        // A rename dialog for a since-deleted playlist closes itself.
        if let Some(dialog) = &self.rename_dialog {
            if !self.playlists.iter().any(|p| p.id == dialog.playlist_id) {
                self.rename_dialog = None;
            }
        }

        // Lazy duration/tag probing: hand newly added tracks to the
        // worker and collect results without blocking the UI.
        if !self.pending_duration.is_empty() {
            // Bounded per frame so a huge import does not clone tens of
            // thousands of paths into the probe channel in one frame.
            let send_count = self.pending_duration.len().min(2048);
            for path in self.pending_duration.drain(..send_count) {
                if self.duration_tx.send(path).is_ok() {
                    self.probes_outstanding += 1;
                }
            }
        }
        // Text (title/artist/album) changes affect search + sort order;
        // duration-only results affect neither. Keeping them apart
        // matters at 10k tracks: probing used to mark the filter dirty
        // on every batch, re-sorting the whole library (with a fresh
        // normalized key per track) dozens of times during startup.
        let mut text_changed = false;
        let mut duration_changed = false;
        let mut cache_changed = false;
        // Corrected names from this batch, applied to playlists in a
        // single pass afterwards (path -> (title, artist)) instead of
        // scanning every playlist for every probe result.
        let mut name_updates: PlaylistNameUpdates = HashMap::new();
        // Bounded per frame: thousands of queued results (e.g. after
        // a big folder import) must not stall one frame.
        let mut probe_budget = 1024usize;
        while probe_budget > 0 {
            let (path, info) = match self.duration_rx.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // Worker gone: outstanding probes will never
                    // land, so do not repaint at 200 ms cadence (or
                    // defer the cache save) forever waiting for them.
                    self.probes_outstanding = 0;
                    self.pending_duration.clear();
                    break;
                }
            };
            probe_budget -= 1;
            self.probes_outstanding = self.probes_outstanding.saturating_sub(1);
            // Some decoders report no total duration; the probe result
            // still enables the seek bar for the playing track.
            if self.current.as_ref() == Some(&path) && self.duration <= 0.0 {
                if let Some(duration) = info.duration {
                    self.duration = duration;
                }
            }
            let Some(track) = self.track_by_path_mut(&path) else {
                continue;
            };
            // Settled now, even when the probe found nothing: the
            // negative result is cached too (validated by
            // size+mtime), so corrupt/untagged files are not
            // re-probed on every launch.
            track.meta_flags |= META_PROBED;
            if track.mtime_ns != UNKNOWN_MTIME_NS {
                cache_changed = true;
            }
            if track.duration.is_none() && info.duration.is_some() {
                track.duration = info.duration;
                duration_changed = true;
            }
            // Embedded tags win over the filename heuristic, which
            // cannot tell "Artist - Title" from "Title - Artist".
            // Apply each tag independently: many files carry only a
            // title (or only an artist), and that half is still
            // better than the filename guess.
            let mut names_changed = false;
            if let Some(title) = &info.title {
                track.meta_flags |= META_TITLE_FROM_TAG;
                if &*track.title != title.as_str() {
                    track.title = shared_label(title.clone());
                    names_changed = true;
                }
            }
            if let Some(artist) = &info.artist {
                track.meta_flags |= META_ARTIST_FROM_TAG;
                if &*track.artist != artist.as_str() {
                    track.artist = shared_label(artist.clone());
                    names_changed = true;
                }
            }
            let mut album_changed = false;
            if let Some(album) = &info.album {
                if &*track.album != album.as_str() {
                    track.album = album.clone().into_boxed_str();
                    album_changed = true;
                }
            }
            if names_changed || album_changed {
                let search_text =
                    build_search_text(&track.title, &track.artist, &track.album, &track.path);
                track.search_text = search_text;
                text_changed = true;
            }
            if names_changed {
                // Only the fields that actually came from a tag sync
                // into playlists: syncing both used to overwrite a
                // saved EXTINF artist with the filename guess when
                // the file carried a title tag but no artist tag
                // (and vice versa).
                name_updates.insert(
                    path,
                    (
                        info.title.as_ref().map(|_| track.title.clone()),
                        info.artist.as_ref().map(|_| track.artist.clone()),
                    ),
                );
            }
        }
        if cache_changed {
            self.mark_cache_dirty();
        }
        if !name_updates.is_empty() {
            // Persist corrected names into playlists too: one pass over
            // saved tracks with O(1) map lookups.
            apply_playlist_name_updates(&mut self.playlists, &name_updates);
            self.mark_dirty();
        }
        if text_changed {
            self.filter_dirty = true;
            // Coalesce: the next batch is already on its way, so a
            // short delay redraws once per batch window instead of
            // once per batch.
            ctx.request_repaint_after(Duration::from_millis(80));
        } else if duration_changed
            || self.probes_outstanding > 0
            || !self.pending_duration.is_empty()
        {
            // Keep frames coming so probe results land while idle,
            // at a cadence that doesn't redraw the whole window
            // 10x/second just to fill in duration labels.
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        // A dead output stream must be recovered before the
        // end-of-track check below can mistake its empty sink for
        // a finished track and skip to the next song in silence.
        if self.state != PlayState::Stopped {
            let resume = self.state == PlayState::Playing;
            self.recover_audio_stream(resume);
        }

        if self.state == PlayState::Playing {
            let sink_empty = self.sink.as_ref().map(|s| s.empty()).unwrap_or(true);
            if sink_empty && self.current.is_some() {
                self.handle_track_ended();
            }
            self.maybe_preload_next();
            // Position + spectrum updates; idle frames stay cheap.
            // Near the track end the repaint tightens so the next
            // track starts within ~10-60 ms of the last sample
            // instead of up to a full 120 ms tick later.
            let remaining =
                (self.duration > 0.0).then(|| self.duration - self.params.position_seconds());
            ctx.request_repaint_after(Duration::from_millis(core::end_repaint_delay_ms(remaining)));
            if self.last_position_saved.elapsed() > Duration::from_secs(5) {
                self.last_position_saved = Instant::now();
                // Tiny sidecar, not a whole-settings rewrite: at
                // 10k playlist tracks this turns a ~1-2 MB
                // write+fsync every 5 s into ~150 bytes.
                self.save_position_sidecar();
            }
        }
        // Windows media keys are polled (see poll_media_keys), which
        // needs frames even while paused/stopped with a track loaded.
        // Only as a fallback: when SMTC is live it owns the keys, and
        // polling too would double-trigger every press.
        #[cfg(windows)]
        if !self.media_session.is_active()
            && self.current.is_some()
            && self.state != PlayState::Playing
        {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        if !self.media_session.is_active() {
            self.poll_media_keys();
        }

        // Probe-cache persistence: collect background-save
        // completions, then dispatch once probing has settled (the
        // common case: one write after a restore/import), or every
        // ~30 s during a very long probe so a crash mid-import
        // still keeps most results. Never per probe result.
        while let Ok((generation, result)) = self.cache_save_rx.try_recv() {
            if self.cache_save_in_flight == Some(generation) {
                self.cache_save_in_flight = None;
            }
            if result.is_err() {
                self.mark_cache_dirty();
                self.cache_save_retry_after = Some(Instant::now() + Duration::from_secs(30));
            }
        }
        if self.cache_dirty
            && self.cache_save_in_flight.is_none()
            && self
                .cache_save_retry_after
                .map(|at| Instant::now() >= at)
                .unwrap_or(true)
        {
            let dirty_for = self
                .cache_dirty_since
                .map(|at| at.elapsed())
                .unwrap_or_default();
            let settled = self.probes_outstanding == 0 && self.pending_duration.is_empty();
            if (settled && dirty_for > Duration::from_millis(1_500))
                || dirty_for > Duration::from_secs(30)
            {
                self.dispatch_cache_save();
            } else if settled {
                // Wake up when the settle delay expires even if the
                // app would otherwise idle with results unsaved.
                ctx.request_repaint_after(Duration::from_millis(1_600));
            }
        } else if self.cache_dirty && self.cache_save_in_flight.is_none() {
            // Blocked only by the failure-retry delay: one wake
            // when it expires, not a poll.
            if let Some(at) = self.cache_save_retry_after {
                ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
            }
        }

        if self.settings_dirty {
            let debounce = Duration::from_millis(700);
            let retry_at = self.save_retry_after;
            if self.settings_changed_at.elapsed() > debounce
                && retry_at.map(|at| Instant::now() >= at).unwrap_or(true)
            {
                self.save_settings_now();
            } else {
                // Exactly one wake when the debounce (or failure
                // retry) expires: without it a change made in the
                // last interaction frame sat unsaved until some
                // unrelated frame happened to run.
                let mut delay = debounce.saturating_sub(self.settings_changed_at.elapsed())
                    + Duration::from_millis(1);
                if let Some(at) = retry_at {
                    delay = delay.max(at.saturating_duration_since(Instant::now()));
                }
                ctx.request_repaint_after(delay);
            }
        }

        self.handle_keyboard(ctx);

        // Publish to the OS media session last, so it reflects
        // everything this frame changed. De-duplicated inside;
        // position-only drift just refreshes the polled value.
        // Skipped entirely when no session is live (macOS, no
        // session bus, Windows 7): building the snapshot allocated
        // four strings per frame for a publish that did nothing.
        if self.media_session.is_active() {
            let media_state = self.media_state();
            self.media_session.publish(media_state);
        }
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        // Don't steal keys while typing in search / playlist name
        // fields, but keep letter shortcuts alive when a button or
        // slider has focus (see FocusKind / shortcut_action).
        let focus = match ctx.memory(|m| m.focused()) {
            None => FocusKind::None,
            Some(id)
                if ["search", "new-playlist", "rename-playlist", "add-playlist"]
                    .iter()
                    .any(|name| text_field_id(name) == id) =>
            {
                FocusKind::Text
            }
            Some(_) => FocusKind::Widget,
        };
        if focus == FocusKind::Text {
            return;
        }
        let presses: Vec<(egui::Key, bool, bool, bool, bool)> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } => Some((
                        *key,
                        modifiers.ctrl || modifiers.command,
                        modifiers.alt,
                        modifiers.shift,
                        *repeat,
                    )),
                    _ => None,
                })
                .collect()
        });
        for (key, ctrl_cmd, alt, shift, repeat) in presses {
            match shortcut_action(key, ctrl_cmd, alt, shift, repeat, focus) {
                Some(Shortcut::TogglePlay) => self.toggle_play(),
                Some(Shortcut::Next) => self.move_track(1),
                Some(Shortcut::Previous) => self.move_track(-1),
                Some(Shortcut::SeekBy(delta)) => {
                    let pos = (self.params.position_seconds() + delta).max(0.0);
                    self.seek_to(pos);
                }
                Some(Shortcut::VolumeBy(delta)) => {
                    self.set_volume(self.volume.saturating_add_signed(delta).min(100));
                }
                Some(Shortcut::ToggleMute) => self.toggle_mute(),
                Some(Shortcut::ToggleQueue) => {
                    self.show_queue = !self.show_queue;
                    self.queue_scroll_pending = self.show_queue;
                }
                Some(Shortcut::FocusSearch) => {
                    // Not while a dialog owns the keyboard: the
                    // search field sits behind it.
                    if self.rename_dialog.is_none() && self.add_dialog.is_none() {
                        self.show_queue = false;
                        ctx.memory_mut(|m| m.request_focus(text_field_id("search")));
                    }
                }
                None => {}
            }
        }
    }

    /// Hardware media keys (play/pause, next, previous, stop).
    ///
    /// egui 0.29's `Key` enum has no media variants and egui-winit
    /// drops those winit events, so they never reach the app on any
    /// platform. On Windows they are polled directly via
    /// GetAsyncKeyState — but only while Samava is the foreground
    /// app, so the keys are never stolen from another player.
    /// (Global/background media control is handled by SMTC on
    /// Windows and MPRIS on Linux — see media_session.rs. This
    /// polling remains only as the fallback for when SMTC is
    /// unavailable, e.g. Windows 7.)
    /// Volume media keys are left to the OS system volume.
    #[cfg(windows)]
    fn poll_media_keys(&mut self) {
        #[link(name = "user32")]
        extern "system" {
            fn GetAsyncKeyState(v_key: i32) -> i16;
            fn GetForegroundWindow() -> *mut std::ffi::c_void;
            fn GetWindowThreadProcessId(hwnd: *mut std::ffi::c_void, process_id: *mut u32) -> u32;
        }
        // VK_MEDIA_NEXT_TRACK / PREV_TRACK / STOP / PLAY_PAUSE.
        const MEDIA_KEYS: [i32; 4] = [0xB0, 0xB1, 0xB2, 0xB3];
        // SAFETY: plain Win32 queries with valid arguments; the
        // foreground window handle is only compared via its pid.
        let foreground_is_us = unsafe {
            let hwnd = GetForegroundWindow();
            let mut pid = 0u32;
            !hwnd.is_null()
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == std::process::id()
        };
        for (index, v_key) in MEDIA_KEYS.iter().enumerate() {
            // SAFETY: GetAsyncKeyState takes a virtual-key code.
            let down = unsafe { GetAsyncKeyState(*v_key) } < 0;
            let pressed = down && !self.media_keys_down[index];
            // Always track the physical state, even unfocused, so a
            // key held while switching to Samava cannot fire late.
            self.media_keys_down[index] = down;
            if !pressed || !foreground_is_us {
                continue;
            }
            match index {
                0 => self.move_track(1),
                1 => self.move_track(-1),
                2 => self.stop_playback(),
                _ => self.toggle_play(),
            }
        }
    }

    #[cfg(not(windows))]
    fn poll_media_keys(&mut self) {}

    fn set_volume(&mut self, volume: u32) {
        self.volume = core::clamp_volume(volume as f64);
        // Any audible level is the unmute target, however it was
        // reached (slider, keys, OS session) — see
        // `core::volume_before_mute_after_set`.
        self.volume_before_mute =
            core::volume_before_mute_after_set(self.volume_before_mute, self.volume);
        self.params.set_volume(self.volume as f32 / 100.0);
        self.mark_dirty();
    }

    fn toggle_mute(&mut self) {
        if self.volume > 0 {
            self.volume_before_mute = self.volume;
            self.set_volume(0);
        } else {
            let restore = if self.volume_before_mute == 0 {
                80
            } else {
                self.volume_before_mute
            };
            self.set_volume(restore);
        }
    }

    // --- UI pieces ---

    /// Clearly visible GitHub mark in a bordered chip (top bar and footer).
    /// `with_label` adds the word "GitHub" beside the icon where space allows.
    fn github_button(&self, ui: &mut egui::Ui, with_label: bool) -> bool {
        let width = if with_label { 96.0 } else { 40.0 };
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 40.0), egui::Sense::click());
        let painter = ui.painter();
        painter.rect_filled(
            rect,
            egui::Rounding::same(11.0),
            if response.hovered() {
                egui::Color32::from_rgb(0x2b, 0x29, 0x3d)
            } else {
                SURFACE_RAISED
            },
        );
        painter.rect_stroke(
            rect,
            egui::Rounding::same(11.0),
            egui::Stroke::new(
                1.0_f32,
                if response.hovered() {
                    ACCENT_STRONG
                } else {
                    LINE
                },
            ),
        );
        let icon_center = if with_label {
            egui::pos2(rect.left() + 19.0, rect.center().y)
        } else {
            rect.center()
        };
        let icon_rect = egui::Rect::from_center_size(icon_center, egui::vec2(21.0, 21.0));
        egui::Image::new(&self.github_texture)
            .tint(if response.hovered() { TEXT } else { MUTED })
            .paint_at(ui, icon_rect);
        if with_label {
            painter.text(
                egui::pos2(rect.left() + 34.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                "GitHub",
                egui::FontId::proportional(12.0),
                if response.hovered() { TEXT } else { MUTED },
            );
        }
        focus_ring(ui, &response, 11.0);
        let github_tip = self.t().github_tip;
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Link, true, sr_text(github_tip))
        });
        response
            .on_hover_text(self.tr(self.t().github_tip))
            .clicked()
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::default()
            .fill(BG)
            .inner_margin(egui::Margin::symmetric(18.0, 12.0));
        egui::TopBottomPanel::top("topbar")
            .frame(frame)
            .show(ctx, |ui| {
                // Narrow / high-zoom: the Persian brand subtitle is
                // the widest brand element and pushed Add music /
                // Add folder off the edge; drop it and shrink the
                // mark so every action stays reachable.
                let compact_bar = top_bar_compact(ctx.screen_rect().width());
                ui.horizontal(|ui| {
                    let mark = if compact_bar { 36.0 } else { 44.0 };
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(mark, mark), egui::Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(rect, egui::Rounding::same(13.0), SURFACE_RAISED);
                    painter.rect_stroke(
                        rect,
                        egui::Rounding::same(13.0),
                        egui::Stroke::new(1.0_f32, ACCENT_STRONG),
                    );
                    draw_music_note(
                        painter,
                        rect.center(),
                        if compact_bar { 12.0 } else { 15.0 },
                        ACCENT,
                    );
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(APP_NAME)
                                .size(if compact_bar { 16.0 } else { 18.0 })
                                .strong()
                                .color(TEXT),
                        );
                        if !compact_bar {
                            sr_label(
                                ui.label(
                                    egui::RichText::new(self.tr(self.t().brand_subtitle))
                                        .size(10.0)
                                        .color(MUTED),
                                ),
                                self.t().brand_subtitle,
                            );
                        }
                    });
                    let wide = ctx.screen_rect().width() >= 1120.0;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.github_button(ui, wide) {
                            ctx.open_url(egui::OpenUrl::new_tab(GITHUB_URL));
                        }
                        let lang_label = if self.lang == i18n::Lang::Fa {
                            "EN"
                        } else {
                            "FA"
                        };
                        if sr_button(
                            ui.add(
                                egui::Button::new(
                                    egui::RichText::new(lang_label)
                                        .size(11.0)
                                        .strong()
                                        .color(ACCENT),
                                )
                                .fill(SURFACE_RAISED)
                                .stroke(egui::Stroke::new(1.0_f32, LINE))
                                .rounding(egui::Rounding::same(11.0))
                                .min_size(egui::vec2(48.0, 40.0)),
                            ),
                            self.t().language_tip,
                        )
                        .on_hover_text(self.tr(self.t().language_tip))
                        .clicked()
                        {
                            self.lang = self.lang.toggled();
                            self.message = self.tr(self.t().ready);
                            self.mark_dirty();
                            self.save_settings_now();
                        }
                        if sr_button(
                            ui.add(
                                egui::Button::new(
                                    egui::RichText::new(self.tr(self.t().add_folder))
                                        .color(ON_ACCENT)
                                        .strong(),
                                )
                                .fill(ACCENT)
                                .rounding(egui::Rounding::same(11.0))
                                .min_size(egui::vec2(0.0, 40.0)),
                            ),
                            self.t().add_folder,
                        )
                        .clicked()
                        {
                            self.pick_folder();
                        }
                        if sr_button(
                            ui.add(
                                egui::Button::new(self.tr(self.t().add_music))
                                    .fill(SURFACE_RAISED)
                                    .stroke(egui::Stroke::new(1.0_f32, LINE))
                                    .rounding(egui::Rounding::same(11.0))
                                    .min_size(egui::vec2(0.0, 40.0)),
                            ),
                            self.t().add_music,
                        )
                        .clicked()
                        {
                            self.pick_files();
                        }
                        let status = if self.tracks.is_empty() {
                            self.tr(self.t().music_stays_device).to_string()
                        } else {
                            self.pick_lazy(
                                || {
                                    format!(
                                        "{} track{} ready",
                                        self.tracks.len(),
                                        if self.tracks.len() == 1 { "" } else { "s" }
                                    )
                                },
                                || format!("{} آهنگ آماده است", self.tracks.len()),
                            )
                        };
                        // Status text is the first thing to go on narrow
                        // windows so the action buttons never clip.
                        if wide {
                            sr_label(
                                ui.label(
                                    egui::RichText::new(status.clone()).size(11.5).color(MUTED),
                                ),
                                &status,
                            );
                        }
                    });
                });
            });
    }

    fn footer(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::default()
            .fill(BG)
            .inner_margin(egui::Margin::symmetric(18.0, 7.0));
        egui::TopBottomPanel::bottom("footer")
            .frame(frame)
            .show(ctx, |ui| {
                let width = ctx.screen_rect().width();
                header_row(self.is_rtl(), ui, |ui| {
                    // Reserve room for the owner attribution + GitHub chip;
                    // the status message truncates instead of overlapping.
                    let reserve = if width >= 1180.0 { 650.0 } else { 340.0 };
                    let max_chars = (((width - reserve - 36.0).max(120.0)) / 6.0) as usize;
                    // Display truncates in logical order (a shaped
                    // Persian message truncated as-is lost its
                    // beginning); the screen-reader name is the full
                    // status message. On very narrow / high-zoom
                    // windows the message yields entirely so the
                    // owner attribution and chips never clip.
                    if footer_show_message(width) {
                        let logical = sr_text(&self.message);
                        sr_label(
                            ui.label(
                                egui::RichText::new(display_truncated(&logical, max_chars))
                                    .size(11.0)
                                    .color(MUTED),
                            ),
                            &self.message,
                        );
                    }
                    ui.with_layout(self.trailing_layout(), |ui| {
                        if self.github_button(ui, false) {
                            ctx.open_url(egui::OpenUrl::new_tab(GITHUB_URL));
                        }
                        if sr_button(
                            ui.add(
                                egui::Button::new(
                                    egui::RichText::new(self.tr(self.t().donate))
                                        .size(11.0)
                                        .strong()
                                        .color(ACCENT),
                                )
                                .fill(SURFACE_RAISED)
                                .stroke(egui::Stroke::new(1.0_f32, LINE))
                                .rounding(egui::Rounding::same(11.0))
                                .min_size(egui::vec2(0.0, 36.0)),
                            ),
                            self.t().donate_tip,
                        )
                        .on_hover_text(self.tr(self.t().donate_tip))
                        .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(DONATE_URL));
                        }
                        if sr_button(
                            ui.add(
                                egui::Button::new(
                                    egui::RichText::new(format!("{APP_NAME} by SAMYARBAHRAMI"))
                                        .size(11.0)
                                        .color(MUTED),
                                )
                                .frame(false)
                                .min_size(egui::vec2(0.0, 36.0)),
                            ),
                            self.t().owner_github_tip,
                        )
                        .on_hover_text(self.tr(self.t().owner_github_tip))
                        .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(GITHUB_URL));
                        }
                        if width >= 1180.0 {
                            sr_label(
                                ui.label(
                                    egui::RichText::new(self.tr(self.t().private_note))
                                        .size(10.5)
                                        .color(QUIET),
                                ),
                                self.t().private_note,
                            );
                        }
                    });
                });
            });
    }

    /// Sort combo + Clear-library chip (the trailing end of the
    /// library filter row; its own row on narrow panels — see
    /// library_panel). Both disable on an empty library instead of
    /// looking live and doing nothing.
    fn sort_clear_controls(&mut self, ui: &mut egui::Ui) {
        let has_tracks = !self.tracks.is_empty();
        if ui
            .add_enabled_ui(has_tracks, |ui| {
                chip_button(ui, self.tr(self.t().clear_library), false)
            })
            .inner
            .on_hover_text(self.tr(self.t().clear_library_tip))
            .clicked()
            && !self.tracks.is_empty()
        {
            self.tracks.clear();
            self.track_index.clear();
            self.selected.clear();
            self.cover_cache.clear();
            // Cancel in-flight imports (their batches are
            // discarded) and any pending startup restore, so
            // cleared tracks do not stream back in.
            self.import_generation.fetch_add(1, Ordering::Relaxed);
            // Queued probes for cleared tracks would otherwise keep
            // the worker reading thousands of files nobody wants.
            self.pending_duration.clear();
            self.pending_startup = None;
            self.restore_context = None;
            self.deferred_restore = None;
            if self.current.is_none() {
                self.queue.clear();
                self.queue_base.clear();
                self.queue_pos = 0;
            }
            self.mark_dirty();
            self.filter_dirty = true;
            self.message = self.pick(
                "Library cleared. Your files and playlists are untouched.".to_string(),
                "کتابخانه پاک شد. فایل‌ها و لیست‌های پخش شما دست نخورده‌اند.".to_string(),
            );
        }
        let mut sort = self.sort_mode;
        let sort_label = match sort {
            SortMode::Title => self.t().sort_title,
            SortMode::Artist => self.t().sort_artist,
            SortMode::Size => self.t().sort_size,
            SortMode::RecentlyAdded => self.t().sort_recent,
        };
        let sort_response = ui
            .add_enabled_ui(has_tracks, |ui| {
                egui::ComboBox::from_id_salt("sort-mode")
                    .selected_text(self.tr(sort_label))
                    .show_ui(ui, |ui| {
                        // sr_toggle: egui would otherwise announce the
                        // display-shaped Persian item text as-is.
                        for (mode, label) in [
                            (SortMode::Title, self.t().title),
                            (SortMode::Artist, self.t().artist),
                            (SortMode::Size, self.t().size),
                            (SortMode::RecentlyAdded, self.t().recently_added),
                        ] {
                            let selected = sort == mode;
                            sr_toggle(
                                ui.selectable_value(&mut sort, mode, self.tr(label)),
                                label,
                                selected,
                            );
                        }
                    })
                    .response
            })
            .inner;
        sort_response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, has_tracks, sr_text(sort_label))
        });
        if sort != self.sort_mode {
            self.sort_mode = sort;
            self.filter_dirty = true;
            self.mark_dirty();
        }
    }

    fn library_panel(&mut self, ui: &mut egui::Ui) {
        let mut actions: Vec<Action> = Vec::new();
        panel_frame().show(ui, |ui| {
            // Fill the central area even when the content is short
            // (empty library / no matches), so the card edge does
            // not stop mid-window.
            ui.set_min_height(ui.available_height());
            header_row(self.is_rtl(), ui, |ui| {
                self.title_block(
                    ui,
                    self.tr(self.t().your_collection),
                    self.tr(self.t().music_library),
                    22.0,
                );
                ui.with_layout(self.trailing_layout(), |ui| {
                    let count_label = self.pick_lazy(
                        || {
                            format!(
                                "{} track{}",
                                self.tracks.len(),
                                if self.tracks.len() == 1 { "" } else { "s" }
                            )
                        },
                        || format!("{} آهنگ", self.tracks.len()),
                    );
                    sr_label(
                        ui.label(
                            egui::RichText::new(count_label.as_str())
                                .size(11.0)
                                .color(MUTED),
                        ),
                        &count_label,
                    );
                });
            });

            ui.add_space(8.0);
            self.playlist_chips(ui);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let search_hint = self.tr(self.t().search_hint);
                let rtl = self.is_rtl();
                let search = egui::TextEdit::singleline(&mut self.search)
                    .id(text_field_id("search"))
                    .hint_text(search_hint)
                    .horizontal_align(if rtl {
                        egui::Align::RIGHT
                    } else {
                        egui::Align::LEFT
                    })
                    .desired_width((ui.available_width() - 198.0).max(110.0));
                let search_response = ui.add(search);
                let search_response =
                    sr_text_edit(search_response, self.t().search_hint, &self.search);
                if search_response.changed() {
                    self.filter_dirty = true;
                }
                let add_enabled = !self.selected.is_empty();
                if sr_button(
                    ui.add_enabled(
                        add_enabled,
                        egui::Button::new(format!(
                            "{} ({})",
                            self.tr(self.t().add_selected),
                            self.selected.len()
                        ))
                        .fill(SURFACE_RAISED)
                        .stroke(egui::Stroke::new(1.0_f32, LINE))
                        .rounding(egui::Rounding::same(10.0))
                        .min_size(egui::vec2(0.0, 36.0)),
                    ),
                    &format!("{} ({})", self.t().add_selected, self.selected.len()),
                )
                .on_hover_text(self.tr(self.t().add_selected_tip))
                .clicked()
                {
                    // All selected tracks, not only those visible under
                    // the current search/filter: the button count is the
                    // full selection, and completing the dialog clears
                    // it — hidden selections were silently dropped.
                    let paths: Vec<SharedPath> = self
                        .tracks
                        .iter()
                        .map(|t| t.path.clone())
                        .filter(|p| self.selected.contains(p))
                        .collect();
                    actions.push(Action::AddToPlaylist(paths));
                }
            });

            ui.add_space(6.0);
            let narrow_filter_row = ui.available_width() < 540.0;
            header_row(self.is_rtl(), ui, |ui| {
                for (mode, label) in [
                    (FilterMode::All, self.tr(self.t().all)),
                    (FilterMode::Favorites, self.tr(self.t().favorites)),
                    (FilterMode::Playlists, self.tr(self.t().playlists)),
                ] {
                    if sr_toggle(
                        chip_button(ui, &label, self.filter_mode == mode),
                        &label,
                        self.filter_mode == mode,
                    )
                    .clicked()
                        && self.filter_mode != mode
                    {
                        self.filter_mode = mode;
                        self.filter_dirty = true;
                    }
                }
                if !narrow_filter_row {
                    ui.with_layout(self.trailing_layout(), |ui| {
                        self.sort_clear_controls(ui);
                    });
                }
            });
            if narrow_filter_row {
                // Chips + sort/clear cannot share ~330pt (high UI
                // zoom): they used to overlap, hiding the Playlists
                // chip under the sort combo. Second row instead.
                ui.add_space(2.0);
                header_row(self.is_rtl(), ui, |ui| {
                    ui.with_layout(self.trailing_layout(), |ui| {
                        self.sort_clear_controls(ui);
                    });
                });
            }

            // On short windows with an empty library the drop zone
            // is redundant with the empty state's Choose-music
            // button, and keeping both pushed that button below
            // the panel edge at 980x640. Dropping files anywhere
            // on the window still works.
            let show_drop_zone =
                !(self.tracks.is_empty() && ui.ctx().screen_rect().height() < 720.0);
            if show_drop_zone {
                ui.add_space(8.0);
                let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
                let drop_frame = egui::Frame::default()
                    .fill(if hovering {
                        ACCENT_TINT
                    } else {
                        SURFACE_RAISED
                    })
                    .rounding(egui::Rounding::same(14.0))
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        if hovering { ACCENT } else { LINE },
                    ))
                    .inner_margin(egui::Margin::symmetric(14.0, 9.0));
                let drop_width = ui.available_width();
                drop_frame.show(ui, |ui| {
                    ui.set_min_width(drop_width - 28.0);
                    header_row(self.is_rtl(), ui, |ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            rect,
                            egui::Rounding::same(10.0),
                            egui::Color32::from_rgba_unmultiplied(0xb4, 0x9b, 0xff, 30),
                        );
                        draw_music_note(ui.painter(), rect.center(), 11.0, ACCENT);
                        text_block(
                            self.is_rtl(),
                            ui,
                            &[
                                (
                                    if hovering {
                                        self.tr(self.t().drop_to_add)
                                    } else {
                                        self.tr(self.t().drop_here)
                                    },
                                    12.5,
                                    TEXT,
                                    true,
                                ),
                                (self.tr(self.t().drop_hint), 10.5, MUTED, false),
                            ],
                        );
                    });
                });
            }
            ui.add_space(8.0);
            if self.tracks.is_empty() {
                // Compact on short windows (980x640, high zoom) so
                // the hint and Choose-music button stay on screen
                // instead of clipping below the panel edge.
                let compact = ui.available_height() < 330.0;
                ui.vertical_centered(|ui| {
                    ui.add_space(if compact { 10.0 } else { 46.0 });
                    let icon = if compact { 56.0 } else { 78.0 };
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(icon, icon), egui::Sense::hover());
                    ui.painter().rect_filled(
                        rect,
                        egui::Rounding::same(24.0),
                        egui::Color32::from_rgb(0x33, 0x2a, 0x4d),
                    );
                    draw_music_note(ui.painter(), rect.center(), icon * 0.31, ACCENT);
                    ui.add_space(10.0);
                    sr_label(
                        ui.label(
                            egui::RichText::new(self.tr(self.t().empty_title))
                                .size(15.0)
                                .strong()
                                .color(TEXT),
                        ),
                        self.t().empty_title,
                    );
                    sr_label(
                        ui.label(
                            egui::RichText::new(self.tr(self.t().tagline))
                                .size(11.5)
                                .color(ACCENT),
                        ),
                        self.t().tagline,
                    );
                    sr_label(
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(self.tr(self.t().empty_hint))
                                    .size(11.5)
                                    .color(MUTED),
                            )
                            .wrap(),
                        ),
                        self.t().empty_hint,
                    );
                    ui.add_space(8.0);
                    if sr_button(
                        ui.add(
                            egui::Button::new(
                                egui::RichText::new(self.tr(self.t().choose_music))
                                    .color(ON_ACCENT)
                                    .strong(),
                            )
                            .fill(ACCENT)
                            .rounding(egui::Rounding::same(11.0))
                            .min_size(egui::vec2(0.0, 40.0)),
                        ),
                        self.t().choose_music,
                    )
                    .clicked()
                    {
                        self.pick_files();
                    }
                });
            } else if self.filtered.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(if ui.available_height() < 240.0 {
                        12.0
                    } else {
                        40.0
                    });
                    sr_label(
                        ui.label(
                            egui::RichText::new(self.tr(self.t().no_match))
                                .size(13.0)
                                .color(MUTED),
                        ),
                        self.t().no_match,
                    );
                });
            } else {
                let row_height = 56.0;
                let count = self.filtered.len();
                let row_labels = (
                    self.tr(self.t().play_menu),
                    self.tr(self.t().add_to_playlist_menu),
                    self.tr(self.t().remove_from_library_menu),
                    self.tr(self.t().add_favorite_tip),
                    self.tr(self.t().remove_favorite_tip),
                    self.tr(self.t().add_to_playlist_tip),
                    // Logical, not shaped: the subtitle line is
                    // shaped as a whole after truncation (below).
                    self.t().local_audio.to_string(),
                    self.tr(self.t().select_track),
                    self.tr(self.t().now_playing),
                );
                let tracks = &self.tracks;
                let cover_cache = &self.cover_cache;
                let filtered = &self.filtered;
                let current = &self.current;
                let favorites = &self.favorites;
                let selected = &mut self.selected;
                let playing = self.state == PlayState::Playing;
                egui::ScrollArea::vertical()
                    .id_salt("library-list")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_height, count, |ui, range| {
                        for row in range {
                            let track = &tracks[filtered[row]];
                            let is_current = current.as_ref() == Some(&track.path);
                            ui.horizontal(|ui| {
                                ui.set_height(row_height - 4.0);
                                let mut checked = selected.contains(&track.path);
                                let checkbox = ui.checkbox(&mut checked, "");
                                let checkbox = sr_toggle(
                                    checkbox,
                                    &format!("{}: {}", row_labels.7, track.title),
                                    checked,
                                );
                                if checkbox.changed() {
                                    if checked {
                                        selected.insert(track.path.clone());
                                    } else {
                                        selected.remove(&track.path);
                                    }
                                }
                                let width = (ui.available_width() - 164.0).max(120.0);
                                let (rect, response) = ui.allocate_exact_size(
                                    egui::vec2(width, row_height - 6.0),
                                    egui::Sense::click(),
                                );
                                let painter = ui.painter();
                                // Every row is a quiet card; the current
                                // track gets an accent wash, edge and bar.
                                painter.rect_filled(
                                    rect,
                                    egui::Rounding::same(13.0),
                                    if is_current {
                                        ACCENT_TINT
                                    } else if response.hovered() {
                                        egui::Color32::from_rgb(0x24, 0x23, 0x33)
                                    } else {
                                        egui::Color32::from_rgb(0x20, 0x1f, 0x2b)
                                    },
                                );
                                if is_current {
                                    painter.rect_stroke(
                                        rect,
                                        egui::Rounding::same(13.0),
                                        egui::Stroke::new(1.0_f32, ACCENT_STRONG),
                                    );
                                    painter.rect_filled(
                                        egui::Rect::from_min_max(
                                            egui::pos2(rect.left(), rect.top() + 10.0),
                                            egui::pos2(rect.left() + 3.5, rect.bottom() - 10.0),
                                        ),
                                        egui::Rounding::same(2.0),
                                        ACCENT,
                                    );
                                }
                                let icon_rect = egui::Rect::from_center_size(
                                    egui::pos2(rect.left() + 27.0, rect.center().y),
                                    egui::vec2(38.0, 38.0),
                                );
                                // Cached art (playing/recent tracks
                                // only — rows never trigger probing)
                                // replaces the note tile when present.
                                match cover_cache
                                    .peek(&track.path)
                                    .and_then(|cached| cached.as_ref())
                                {
                                    Some(cover) => paint_cover(painter, icon_rect, 11.0, cover),
                                    None => {
                                        painter.rect_filled(
                                            icon_rect,
                                            egui::Rounding::same(11.0),
                                            if is_current {
                                                ACCENT_STRONG
                                            } else {
                                                egui::Color32::from_rgb(0x30, 0x2c, 0x44)
                                            },
                                        );
                                        draw_music_note(
                                            painter,
                                            icon_rect.center(),
                                            11.0,
                                            if is_current { TEXT } else { ACCENT },
                                        );
                                    }
                                }
                                let max_chars = ((width - 84.0) / 7.0).max(8.0) as usize;
                                // Persian titles read right-to-left: align
                                // them to the right edge of the text area.
                                let rtl_title = i18n::contains_arabic_script(&track.title);
                                let (text_x, text_align) = if rtl_title {
                                    (rect.right() - 14.0, egui::Align2::RIGHT_CENTER)
                                } else {
                                    (rect.left() + 56.0, egui::Align2::LEFT_CENTER)
                                };
                                painter.text(
                                    egui::pos2(text_x, rect.center().y - 9.0),
                                    text_align,
                                    display_truncated(&track.title, max_chars),
                                    egui::FontId::proportional(13.0),
                                    if is_current { ACCENT } else { TEXT },
                                );
                                painter.text(
                                    egui::pos2(text_x, rect.center().y + 10.0),
                                    text_align,
                                    display_truncated(
                                        &format!(
                                            "{} · {}",
                                            if &*track.artist == "Local audio" {
                                                row_labels.6.as_str()
                                            } else {
                                                &track.artist
                                            },
                                            core::format_bytes(track.size)
                                        ),
                                        max_chars,
                                    ),
                                    egui::FontId::proportional(10.5),
                                    MUTED,
                                );
                                focus_ring(ui, &response, 13.0);
                                sr_button(
                                    response.clone(),
                                    &format!(
                                        "{} — {}{}",
                                        track.title,
                                        if &*track.artist == "Local audio" {
                                            row_labels.6.as_str()
                                        } else {
                                            &track.artist
                                        },
                                        if is_current {
                                            format!(" · {}", row_labels.8)
                                        } else {
                                            String::new()
                                        }
                                    ),
                                );
                                if response.clicked() {
                                    actions.push(Action::PlayTrack(track.path.clone()));
                                }
                                // Keyboard path to the context menu's
                                // one exclusive action: Delete removes
                                // the focused track from the library
                                // (files/playlists kept, like the menu).
                                if response.has_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Delete))
                                {
                                    actions.push(Action::RemoveTrack(track.path.clone()));
                                }
                                response.context_menu(|ui| {
                                    if sr_button(ui.button(row_labels.0.clone()), &row_labels.0)
                                        .clicked()
                                    {
                                        actions.push(Action::PlayTrack(track.path.clone()));
                                        ui.close_menu();
                                    }
                                    if sr_button(ui.button(row_labels.1.clone()), &row_labels.1)
                                        .clicked()
                                    {
                                        actions
                                            .push(Action::AddToPlaylist(vec![track.path.clone()]));
                                        ui.close_menu();
                                    }
                                    if sr_button(ui.button(row_labels.2.clone()), &row_labels.2)
                                        .clicked()
                                    {
                                        actions.push(Action::RemoveTrack(track.path.clone()));
                                        ui.close_menu();
                                    }
                                });

                                if is_current && playing {
                                    // Mini equalizer bars mark the playing row.
                                    let (bars, _) = ui.allocate_exact_size(
                                        egui::vec2(18.0, 18.0),
                                        egui::Sense::hover(),
                                    );
                                    for (i, h) in [7.0_f32, 13.0, 9.0].iter().enumerate() {
                                        let x = bars.left() + i as f32 * 6.0;
                                        ui.painter().rect_filled(
                                            egui::Rect::from_min_max(
                                                egui::pos2(x, bars.bottom() - h),
                                                egui::pos2(x + 3.5, bars.bottom()),
                                            ),
                                            egui::Rounding::same(1.5),
                                            MINT,
                                        );
                                    }
                                }
                                let duration_text = track
                                    .duration
                                    .map(core::format_time)
                                    .unwrap_or_else(|| "--:--".to_string());
                                ui.add_sized(
                                    [38.0, 20.0],
                                    egui::Label::new(
                                        egui::RichText::new(duration_text).size(10.5).color(MUTED),
                                    ),
                                );
                                let fav = favorites.contains(&track.path);
                                if heart_button(
                                    ui,
                                    fav,
                                    if fav {
                                        row_labels.4.clone()
                                    } else {
                                        row_labels.3.clone()
                                    },
                                )
                                .clicked()
                                {
                                    actions.push(Action::ToggleFavorite(track.path.clone()));
                                }
                                if sr_button(
                                    ui.add(
                                        egui::Button::new("+")
                                            .fill(SURFACE_RAISED)
                                            .rounding(egui::Rounding::same(9.0))
                                            .min_size(egui::vec2(40.0, 40.0)),
                                    ),
                                    &row_labels.5,
                                )
                                .on_hover_text(row_labels.5.clone())
                                .clicked()
                                {
                                    actions.push(Action::AddToPlaylist(vec![track.path.clone()]));
                                }
                            });
                        }
                    });
            }
        });
        for action in actions {
            self.apply_action(action);
        }
    }

    fn now_playing_panel(&mut self, ui: &mut egui::Ui) {
        panel_frame().show(ui, |ui| {
            header_row(self.is_rtl(), ui, |ui| {
                // Reserve the spectrum pill (58) + row spacing.
                self.title_block_reserved(
                    ui,
                    self.tr(self.t().on_this_device),
                    self.tr(self.t().now_playing),
                    17.0,
                    66.0,
                );
                ui.with_layout(self.trailing_layout(), |ui| {
                    // Spectrum bars in a pill, reusing the Auto EQ
                    // analysis (cheap, ~5 fps).
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(58.0, 30.0), egui::Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(rect, egui::Rounding::same(10.0), SURFACE_RAISED);
                    painter.rect_stroke(
                        rect,
                        egui::Rounding::same(10.0),
                        egui::Stroke::new(1.0_f32, LINE),
                    );
                    for i in 0..5 {
                        let db = self.params.spectrum(i);
                        let level = ((db + 58.0) / 46.0).clamp(0.06, 1.0);
                        let h = 4.0 + level * 16.0;
                        let x = rect.left() + 9.0 + i as f32 * 9.0;
                        let bar = egui::Rect::from_min_max(
                            egui::pos2(x, rect.bottom() - 6.0 - h),
                            egui::pos2(x + 5.0, rect.bottom() - 6.0),
                        );
                        painter.rect_filled(
                            bar,
                            egui::Rounding::same(2.0),
                            if self.state == PlayState::Playing {
                                MINT
                            } else {
                                MUTED
                            },
                        );
                    }
                });
            });

            // Cover art for the playing track (embedded picture or
            // folder art, probed on a worker — see cover.rs), with
            // the next queue entry prefetched so Next feels instant.
            if let Some(current) = self.current.clone() {
                self.ensure_cover(&current);
                // The track that will actually play next (repeat-one
                // replays the current track; at the queue end there
                // is no auto-advance), matching the queue window's
                // "up next" marker and the decoder preload.
                if let Some(next) =
                    core::next_queue_index(self.queue.len(), self.queue_pos, self.repeat)
                        .and_then(|index| self.queue.get(index).cloned())
                {
                    if next != current {
                        self.ensure_cover(&next);
                    }
                }
            }
            ui.vertical_centered(|ui| {
                ui.add_space(6.0);
                // Responsive square, in egui points (DPI-scaled by
                // eframe): ~half the side column, clamped so it
                // neither crowds the narrow layout nor balloons.
                let art_edge =
                    now_playing_art_edge(ui.available_width(), ui.ctx().screen_rect().height());
                let (rect, art_response) =
                    ui.allocate_exact_size(egui::vec2(art_edge, art_edge), egui::Sense::hover());
                let painter = ui.painter();
                let center = rect.center();
                let playing = self.state == PlayState::Playing;
                // Mean spectrum level: the halo breathes with the
                // music using analysis that already runs (no extra
                // FFT, no extra repaint — playing already repaints).
                let spectrum = (0..5)
                    .map(|i| ((self.params.spectrum(i) + 58.0) / 46.0).clamp(0.0, 1.0))
                    .sum::<f32>()
                    / 5.0;
                let cover = self
                    .current
                    .as_ref()
                    .and_then(|path| self.cover_cache.peek(path))
                    .and_then(|cached| cached.as_ref());
                match cover {
                    Some(cover) => {
                        let [r, g, b] = cover.average_rgb;
                        // Soft glow tinted by the art itself.
                        let glow = egui::epaint::RectShape {
                            rect: rect.expand(4.0 + if playing { spectrum * 7.0 } else { 0.0 }),
                            rounding: egui::Rounding::same(24.0),
                            fill: egui::Color32::from_rgba_unmultiplied(
                                r,
                                g,
                                b,
                                if playing { 52 } else { 30 },
                            ),
                            stroke: egui::Stroke::NONE,
                            blur_width: 20.0,
                            fill_texture_id: Default::default(),
                            uv: egui::Rect::ZERO,
                        };
                        painter.add(egui::Shape::Rect(glow));
                        paint_cover(painter, rect, 20.0, cover);
                        art_response.on_hover_text(self.tr(self.t().album_art));
                    }
                    None => {
                        // Fallback disc: no embedded/folder art (or it
                        // is still being probed — it swaps in when it
                        // lands). Grooves + a marker that orbits with
                        // playback position, so it visibly spins while
                        // playing and freezes when paused, for free.
                        let radius = art_edge / 2.0;
                        painter.circle_filled(
                            center,
                            radius * (0.98 + if playing { spectrum * 0.05 } else { 0.0 }),
                            egui::Color32::from_rgba_unmultiplied(
                                0xb4,
                                0x9b,
                                0xff,
                                if playing { 34 } else { 16 },
                            ),
                        );
                        painter.circle_filled(
                            center,
                            radius * 0.90,
                            egui::Color32::from_rgb(0x26, 0x23, 0x38),
                        );
                        for frac in [0.78, 0.65, 0.52] {
                            painter.circle_stroke(
                                center,
                                radius * frac,
                                egui::Stroke::new(
                                    1.0_f32,
                                    egui::Color32::from_rgb(0x3a, 0x36, 0x52),
                                ),
                            );
                        }
                        // Orbiting groove marker (one revolution per
                        // 12 s of playback) + a fixed light sheen arc.
                        let angle =
                            (self.params.position_seconds() / 12.0 * std::f64::consts::TAU) as f32;
                        let marker = egui::pos2(
                            center.x + radius * 0.71 * angle.cos(),
                            center.y + radius * 0.71 * angle.sin(),
                        );
                        painter.circle_filled(marker, 3.0, MINT);
                        painter.circle_filled(center, radius * 0.42, ACCENT_STRONG);
                        painter.circle_stroke(
                            center,
                            radius * 0.42,
                            egui::Stroke::new(1.0_f32, ACCENT),
                        );
                        draw_music_note(
                            painter,
                            center,
                            radius * 0.24,
                            egui::Color32::from_rgb(0x24, 0x1d, 0x39),
                        );
                        if self.current.is_some() {
                            art_response.on_hover_text(self.tr(self.t().album_art_missing));
                        }
                    }
                }
                ui.add_space(8.0);
                // Logical (unshaped) strings: display shapes them,
                // the screen-reader name must stay logical and
                // untruncated even when the label ellipsizes.
                let (title, artist, album) = match &self.current {
                    Some(path) => self
                        .track_by_path(path)
                        .map(|t| {
                            (
                                t.title.to_string(),
                                t.artist.to_string(),
                                (!t.album.trim().is_empty()).then(|| t.album.to_string()),
                            )
                        })
                        .unwrap_or_else(|| {
                            let stem = path
                                .file_stem()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let (artist, title) = core::split_artist_title(&stem);
                            (title, artist, None)
                        }),
                    None => (
                        self.t().pick_song.to_string(),
                        self.t().music_stays_device.to_string(),
                        None,
                    ),
                };
                sr_label(
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(display_text(&title))
                                .size(15.0)
                                .strong()
                                .color(TEXT),
                        )
                        .wrap_mode(egui::TextWrapMode::Truncate),
                    ),
                    &title,
                );
                sr_label(
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(display_text(&artist))
                                .size(11.0)
                                .color(MUTED),
                        )
                        .wrap_mode(egui::TextWrapMode::Truncate),
                    ),
                    &artist,
                );
                if let Some(album) = album {
                    sr_label(
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(display_text(&album))
                                    .size(10.5)
                                    .color(QUIET),
                            )
                            .wrap_mode(egui::TextWrapMode::Truncate),
                        ),
                        &album,
                    );
                }
            });

            // Seek bar (left-to-right in both languages, like other players).
            let position = self.params.position_seconds();
            let duration = self.duration;
            let mut seek_value = self.seek_drag.unwrap_or(position as f32);
            let seek_response = ui
                .add_enabled_ui(self.current.is_some() && duration > 0.0, |ui| {
                    ui.spacing_mut().slider_width = ui.available_width();
                    ui.add_sized(
                        [ui.available_width(), 36.0],
                        egui::Slider::new(&mut seek_value, 0.0..=(duration.max(1.0) as f32))
                            .show_value(false)
                            .trailing_fill(true),
                    )
                })
                .inner;
            let seek_response = sr_slider(
                seek_response,
                &format!(
                    "{}: {} / {}",
                    self.t().seek_label,
                    core::format_time(position),
                    core::format_time(duration)
                ),
                seek_value as f64,
            )
            .on_hover_text(self.tr(self.t().seek_tip));
            if seek_response.dragged() {
                self.seek_drag = Some(seek_value);
            }
            if seek_response.drag_stopped() {
                let target = self.seek_drag.take().unwrap_or(seek_value) as f64;
                self.seek_to(target);
            } else if seek_response.changed() && !seek_response.dragged() {
                // Keyboard arrows / screen-reader adjustment change
                // the value without a drag; apply it immediately
                // (previously it was silently discarded). The
                // dragged() guard matters: egui reports changed()
                // on every drag frame too, so without it scrubbing
                // seeked the decoder continuously instead of once
                // on release (drag_stopped above).
                self.seek_to(seek_value as f64);
            }
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(core::format_time(
                        self.seek_drag.map(|v| v as f64).unwrap_or(position),
                    ))
                    .size(10.5)
                    .color(MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(core::format_time(duration))
                            .size(10.5)
                            .color(MUTED),
                    );
                });
            });

            // Transport: two rows so nothing clips in the narrow side
            // column — Prev / Play / Next / Favorite, then Repeat and
            // Shuffle as two equal halves.
            ui.horizontal(|ui| {
                let total = ui.available_width();
                let play_width = (total - 40.0 - 40.0 - 40.0 - 24.0).clamp(84.0, 150.0);
                let heart_width = if self.current.is_some() { 48.0 } else { 0.0 };
                let used = 40.0 + play_width + 40.0 + heart_width + 16.0;
                ui.add_space(((total - used) / 2.0).max(0.0));
                if icon_button(
                    ui,
                    Icon::Prev,
                    self.current.is_some(),
                    self.tr(self.t().previous_tip),
                )
                .clicked()
                {
                    self.move_track(-1);
                }
                let play_label = self.tr(if self.state == PlayState::Playing {
                    self.t().pause
                } else {
                    self.t().play
                });
                let play_button = egui::Button::new(
                    egui::RichText::new(play_label.as_str())
                        .size(14.0)
                        .strong()
                        .color(ON_ACCENT),
                )
                .fill(ACCENT)
                .rounding(egui::Rounding::same(13.0))
                .min_size(egui::vec2(play_width, 42.0));
                if sr_button(ui.add(play_button), &play_label)
                    .on_hover_text(self.tr(self.t().play_pause_tip))
                    .clicked()
                {
                    self.toggle_play();
                }
                if icon_button(
                    ui,
                    Icon::Next,
                    self.current.is_some(),
                    self.tr(self.t().next_tip),
                )
                .clicked()
                {
                    self.move_track(1);
                }
                if let Some(current) = self.current.clone() {
                    let fav = self.favorites.contains(&current);
                    if heart_button(ui, fav, self.tr(self.t().favorite_tip)).clicked() {
                        self.apply_action(Action::ToggleFavorite(current));
                    }
                }
            });
            ui.add_space(2.0);
            ui.columns(2, |cols| {
                let repeat_label = self.tr(self.t().repeat);
                let repeat_tip = self.tr(self.t().repeat_tip);
                cols[0].vertical_centered(|ui| {
                    if toggle_button_sized(ui, &repeat_label, self.repeat, &repeat_tip, 124.0)
                        .clicked()
                    {
                        self.repeat = !self.repeat;
                        if self.repeat && self.shuffle {
                            // Shuffle and Repeat are mutually exclusive.
                            self.shuffle = false;
                            self.rebuild_queue_for_shuffle();
                        }
                        self.mark_dirty();
                    }
                });
                let shuffle_label = self.tr(self.t().shuffle);
                let shuffle_tip = self.tr(self.t().shuffle_tip);
                cols[1].vertical_centered(|ui| {
                    if toggle_button_sized(ui, &shuffle_label, self.shuffle, &shuffle_tip, 124.0)
                        .clicked()
                    {
                        self.shuffle = !self.shuffle;
                        if self.shuffle {
                            // Shuffle and Repeat are mutually exclusive.
                            self.repeat = false;
                        }
                        self.rebuild_queue_for_shuffle();
                        self.mark_dirty();
                    }
                });
            });

            // Play queue: what is playing and what comes next (Q).
            ui.add_space(2.0);
            ui.vertical_centered(|ui| {
                let queue_label = format!("{} ({})", self.tr(self.t().queue), self.queue.len());
                let queue_width = (ui.available_width() - 52.0).clamp(124.0, 300.0);
                if toggle_button_sized(
                    ui,
                    &queue_label,
                    self.show_queue,
                    self.tr(self.t().queue_tip),
                    queue_width,
                )
                .clicked()
                {
                    self.show_queue = !self.show_queue;
                    self.queue_scroll_pending = self.show_queue;
                }
            });

            // Volume.
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if sr_button(
                    ui.add_sized(
                        [44.0, 36.0],
                        egui::Button::new(
                            egui::RichText::new(self.tr(self.t().volume_label))
                                .size(10.5)
                                .strong()
                                .color(if self.volume == 0 { DANGER } else { MUTED }),
                        )
                        .frame(false),
                    ),
                    self.t().mute_tip,
                )
                .on_hover_text(self.tr(self.t().mute_tip))
                .clicked()
                {
                    self.toggle_mute();
                }
                let mut volume = self.volume as f32;
                let slider_width = (ui.available_width() - 48.0).max(80.0);
                ui.spacing_mut().slider_width = slider_width;
                if sr_slider(
                    ui.add_sized(
                        [slider_width, 36.0],
                        egui::Slider::new(&mut volume, 0.0..=100.0)
                            .show_value(false)
                            .trailing_fill(true)
                            .step_by(1.0),
                    ),
                    self.t().volume_full,
                    volume as f64,
                )
                .on_hover_text(self.tr(self.t().volume_tip))
                .changed()
                {
                    self.set_volume(volume.round() as u32);
                }
                ui.add_sized(
                    [40.0, 20.0],
                    egui::Label::new(
                        egui::RichText::new(format!("{}%", self.volume))
                            .size(10.5)
                            .color(MUTED),
                    ),
                );
            });

            // Large, clearly visible Sound Studio button: the panel
            // itself is below Now Playing in the scrolling side
            // column, so on short windows / high zoom it started
            // off-screen with nothing pointing to it. This scrolls
            // it into view (see `scroll_to_studio` in `update`).
            ui.add_space(8.0);
            let studio_label = self.tr(self.t().sound_studio);
            let (rect, response) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::click());
            let painter = ui.painter();
            painter.rect_filled(
                rect,
                egui::Rounding::same(13.0),
                if response.hovered() {
                    ACCENT_TINT
                } else {
                    egui::Color32::from_rgb(0x2a, 0x24, 0x44)
                },
            );
            painter.rect_stroke(
                rect,
                egui::Rounding::same(13.0),
                egui::Stroke::new(
                    1.25_f32,
                    if response.hovered() {
                        ACCENT
                    } else {
                        ACCENT_STRONG
                    },
                ),
            );
            let rtl = self.is_rtl();
            let icon_center = egui::pos2(
                if rtl {
                    rect.right() - 26.0
                } else {
                    rect.left() + 26.0
                },
                rect.center().y,
            );
            draw_sliders_icon(painter, icon_center, 12.0, ACCENT);
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                studio_label.as_str(),
                egui::FontId::proportional(14.5),
                TEXT,
            );
            // Auto EQ state dot at the trailing edge.
            painter.circle_filled(
                egui::pos2(
                    if rtl {
                        rect.left() + 20.0
                    } else {
                        rect.right() - 20.0
                    },
                    rect.center().y,
                ),
                4.5,
                if self.auto_eq { MINT } else { QUIET },
            );
            focus_ring(ui, &response, 13.0);
            if sr_button(response, self.t().sound_studio)
                .on_hover_text(self.tr(self.t().sound_studio_tip))
                .clicked()
            {
                self.scroll_to_studio = true;
            }
        });
    }

    fn effects_panel(&mut self, ui: &mut egui::Ui) {
        studio_frame().show(ui, |ui| {
            // Header: sliders mark + title, Reset on the trailing edge.
            header_row(self.is_rtl(), ui, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(42.0, 42.0), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, egui::Rounding::same(13.0), ACCENT_STRONG);
                painter.rect_stroke(
                    rect,
                    egui::Rounding::same(13.0),
                    egui::Stroke::new(1.0_f32, ACCENT),
                );
                draw_sliders_icon(painter, rect.center(), 13.0, TEXT);
                // Reserve the Reset chip's width (label + button
                // padding + row spacing) so a long Persian eyebrow
                // wraps instead of pushing Reset off the panel.
                let reset_label = self.tr(self.t().reset_fx);
                let reset_reserve = ui
                    .painter()
                    .layout_no_wrap(reset_label.clone(), egui::FontId::proportional(11.5), TEXT)
                    .size()
                    .x
                    + 34.0;
                self.title_block_reserved(
                    ui,
                    self.tr(self.t().software_fx),
                    self.tr(self.t().sound_studio),
                    19.0,
                    reset_reserve,
                );
                ui.with_layout(self.trailing_layout(), |ui| {
                    if chip_button(ui, reset_label, false)
                        .on_hover_text(self.tr(self.t().reset_fx_tip))
                        .clicked()
                    {
                        self.eq = [0.0; 5];
                        for i in 0..5 {
                            self.params.set_eq(i, 0.0);
                        }
                        self.bass = 0.0;
                        self.params.set_bass(0.0);
                        self.width_percent = 100.0;
                        self.params.set_width(1.0);
                        self.reverb_percent = 0.0;
                        self.params.set_reverb(0.0);
                        self.mark_dirty();
                        self.message = self.pick(
                            "Effects reset.".to_string(),
                            "افکت‌ها بازنشانی شدند.".to_string(),
                        );
                    }
                });
            });
            ui.add_space(4.0);
            header_row(self.is_rtl(), ui, |ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.5, MINT);
                sr_label(
                    ui.label(
                        egui::RichText::new(self.tr(self.t().on_this_pc))
                            .size(10.0)
                            .strong()
                            .color(MINT),
                    ),
                    self.t().on_this_pc,
                );
            });
            // Own line, full width: beside the ON THIS DEVICE label the
            // note wrapped mid-phrase (and mirrored badly in
            // Persian), and unwrapped it widened the side column.
            sr_label(
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(self.tr(self.t().fx_note))
                            .size(10.0)
                            .color(MUTED),
                    )
                    .wrap(),
                ),
                self.t().fx_note,
            );
            ui.add_space(8.0);

            // Auto EQ card: switch, strength, automatic Spatial Sound.
            inset_frame(self.auto_eq).show(ui, |ui| {
                header_row(self.is_rtl(), ui, |ui| {
                    // Reserve the switch (48) + row spacing.
                    text_block_reserved(
                        self.is_rtl(),
                        ui,
                        &[
                            (self.tr(self.t().auto_eq), 14.0, TEXT, true),
                            (self.tr(self.t().auto_eq_hint), 10.0, MUTED, false),
                        ],
                        56.0,
                    );
                    ui.with_layout(self.trailing_layout(), |ui| {
                        if toggle_switch(
                            ui,
                            self.auto_eq,
                            self.is_rtl(),
                            self.tr(self.t().auto_eq),
                            self.tr(self.t().auto_eq_tip),
                        ) {
                            self.auto_eq = !self.auto_eq;
                            self.params
                                .auto_enabled
                                .store(self.auto_eq, Ordering::Relaxed);
                            if !self.auto_eq {
                                // Every automatic value goes back to
                                // neutral right away, not whenever the
                                // next analysis chunk arrives (the DSP
                                // already bypasses them while off; this
                                // keeps the displayed effective values
                                // honest and re-enabling transient-free).
                                for i in 0..5 {
                                    self.params.set_auto(i, 0.0);
                                }
                                self.params.set_auto_bass(0.0);
                                self.params.set_auto_width_factor(1.0);
                                self.params.set_auto_reverb(0.0);
                                self.params.set_auto_makeup(0.0);
                            }
                            self.mark_dirty();
                        }
                    });
                });
                if self.auto_eq {
                    ui.add_space(8.0);
                    ui.columns(3, |cols| {
                        for (i, (name, label)) in [
                            ("gentle", self.tr(self.t().strength_gentle)),
                            ("balanced", self.tr(self.t().strength_balanced)),
                            ("strong", self.tr(self.t().strength_strong)),
                        ]
                        .iter()
                        .enumerate()
                        {
                            let is_on = self.auto_strength == *name;
                            let tip = self.tr(self.t().auto_strength_tip);
                            // Mirror in Persian: Gentle starts at the
                            // right, Strong ends at the left.
                            let col = if self.is_rtl() { 2 - i } else { i };
                            cols[col].vertical_centered(|ui| {
                                if toggle_button_sized(ui, label, is_on, &tip, 96.0).clicked()
                                    && !is_on
                                {
                                    self.auto_strength = name.to_string();
                                    self.params.set_auto_strength(strength_factor(name));
                                    self.mark_dirty();
                                }
                            });
                        }
                    });
                }
                ui.add_space(8.0);
                // Spatial Sound is fully automatic with Auto EQ: no manual
                // selector, just a status indicator.
                header_row(self.is_rtl(), ui, |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                    ui.painter().circle_filled(
                        rect.center(),
                        4.5,
                        if self.auto_eq { MINT } else { QUIET },
                    );
                    if self.auto_eq {
                        ui.painter().circle_stroke(
                            rect.center(),
                            7.5,
                            egui::Stroke::new(
                                1.0_f32,
                                egui::Color32::from_rgba_unmultiplied(0x78, 0xdb, 0xc6, 110),
                            ),
                        );
                    }
                    text_block(
                        self.is_rtl(),
                        ui,
                        &[
                            (
                                self.tr(self.t().spatial),
                                12.0,
                                if self.auto_eq { TEXT } else { QUIET },
                                true,
                            ),
                            (
                                if self.auto_eq {
                                    self.tr(self.t().spatial_hint)
                                } else {
                                    self.tr(self.t().spatial_needs_auto)
                                },
                                10.0,
                                MUTED,
                                false,
                            ),
                        ],
                    );
                });
            });
            ui.add_space(8.0);
            header_row(self.is_rtl(), ui, |ui| {
                // Wrap: at ~100 characters this hint is the widest
                // item in the column; unwrapped it widened the whole
                // Sound Studio panel so the 12k band and the slider
                // ends ran off the right edge.
                let hint = if self.auto_eq {
                    self.t().fx_base_hint
                } else {
                    self.t().fx_base_hint_off
                };
                sr_label(
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(self.tr(hint)).size(10.0).color(MUTED),
                        )
                        .wrap(),
                    ),
                    hint,
                );
            });
            ui.add_space(6.0);

            // 5-band EQ rack. Knob = manual base, mint diamond =
            // effective gain (manual + Auto EQ) so movement is visible.
            inset_frame(false).show(ui, |ui| {
                let mut eq_changed = false;
                let auto_db: [f32; 5] = std::array::from_fn(|i| self.params.auto(i));
                let effective_db: [f32; 5] = std::array::from_fn(|i| self.params.effective_eq(i));
                let auto_on = self.auto_eq;
                let auto_label = self.tr(self.t().auto_label);
                let eq_tip = if auto_on {
                    self.tr(self.t().auto_marker_tip)
                } else {
                    self.tr(self.t().fx_slider_tip)
                };
                let equalizer_label = self.t().equalizer;
                let eq = &mut self.eq;
                ui.columns(5, |cols| {
                    for i in 0..5 {
                        cols[i].vertical_centered(|ui| {
                            // Truncate to the column: a label wider
                            // than its fifth of the rack would widen
                            // the rack past the panel edge.
                            let shown = effective_db[i];
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("{shown:+.0} dB"))
                                        .size(10.5)
                                        .strong()
                                        .color(if auto_on { MINT } else { TEXT }),
                                )
                                .wrap_mode(egui::TextWrapMode::Truncate),
                            );
                            if eq_slider(
                                ui,
                                &mut eq[i],
                                shown,
                                auto_on,
                                &format!(
                                    "{} {} Hz (dB)",
                                    // Logical (unshaped) name for screen readers.
                                    equalizer_label,
                                    EQ_LABELS[i]
                                ),
                            )
                            .on_hover_text(eq_tip.clone())
                            .changed()
                            {
                                eq_changed = true;
                            }
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(EQ_LABELS[i]).size(10.5).color(MUTED),
                                )
                                .wrap_mode(egui::TextWrapMode::Truncate),
                            );
                            if auto_on {
                                let auto_text = format!("{auto_label} {:+.1}", auto_db[i]);
                                sr_label(
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(auto_text.as_str())
                                                .size(9.5)
                                                .color(MINT),
                                        )
                                        .wrap_mode(egui::TextWrapMode::Truncate),
                                    ),
                                    &auto_text,
                                );
                            }
                        });
                    }
                });
                if eq_changed {
                    for i in 0..5 {
                        self.params.set_eq(i, self.eq[i]);
                    }
                    self.mark_dirty();
                }
            });
            ui.add_space(10.0);

            // Bass / Width / Reverb: manual base + Auto EQ correction,
            // effective value always visible (see fx_range_row).
            let labels = FxRowLabels {
                effective_tip: self.tr(self.t().fx_effective_tip),
                slider_tip: self.tr(self.t().fx_slider_tip),
            };
            let you = self.tr(self.t().you_label);
            let auto = self.tr(self.t().auto_label);
            let mut bass = self.bass;
            if fx_range_row(
                self.is_rtl(),
                ui,
                &self.tr(self.t().bass),
                self.t().bass,
                &mut bass,
                -12.0..=12.0,
                self.params.effective_bass(),
                self.auto_eq.then(|| {
                    if self.is_rtl() {
                        format!(
                            "{auto} {:+.1} dB · {you} {:+.0} dB",
                            self.params.auto_bass(),
                            self.bass
                        )
                    } else {
                        format!(
                            "{you} {:+.0} dB · {auto} {:+.1} dB",
                            self.bass,
                            self.params.auto_bass()
                        )
                    }
                }),
                &labels,
                |v| format!("{v:+.0} dB"),
            ) {
                self.bass = bass;
                self.params.set_bass(bass);
                self.mark_dirty();
            }
            ui.add_space(6.0);
            let mut width = self.width_percent;
            if fx_range_row(
                self.is_rtl(),
                ui,
                &self.tr(self.t().width),
                self.t().width,
                &mut width,
                0.0..=200.0,
                self.params.effective_width() * 100.0,
                self.auto_eq.then(|| {
                    if self.is_rtl() {
                        format!(
                            "{auto} ×{:.2} · {you} {:.0}%",
                            self.params.auto_width_factor(),
                            self.width_percent
                        )
                    } else {
                        format!(
                            "{you} {:.0}% · {auto} ×{:.2}",
                            self.width_percent,
                            self.params.auto_width_factor()
                        )
                    }
                }),
                &labels,
                |v| format!("{v:.0}%"),
            ) {
                self.width_percent = width;
                self.params.set_width(width / 100.0);
                self.mark_dirty();
            }
            ui.add_space(6.0);
            let mut reverb = self.reverb_percent;
            if fx_range_row(
                self.is_rtl(),
                ui,
                &self.tr(self.t().reverb),
                self.t().reverb,
                &mut reverb,
                0.0..=60.0,
                self.params.effective_reverb() * 100.0,
                self.auto_eq.then(|| {
                    // Show the room actually added on top of the manual
                    // amount (after headroom scaling), in points.
                    let added = self.params.effective_reverb() * 100.0 - self.reverb_percent;
                    if self.is_rtl() {
                        format!("{auto} {added:+.0}% · {you} {:.0}%", self.reverb_percent)
                    } else {
                        format!("{you} {:.0}% · {auto} {added:+.0}%", self.reverb_percent)
                    }
                }),
                &labels,
                |v| format!("{v:.0}%"),
            ) {
                self.reverb_percent = reverb;
                self.params.set_reverb(reverb / 100.0);
                self.mark_dirty();
            }
        });
    }

    /// Always-visible playlist navigation: "All tracks" plus one chip per
    /// playlist (name + track count). Clicking a chip opens that playlist
    /// in the main view; this is the primary way to select a playlist.
    fn playlist_chips(&mut self, ui: &mut egui::Ui) {
        // No per-frame snapshot: chips borrow playlist ids/names and
        // clone an id only when actually clicked. Labels are the
        // one unavoidable allocation (egui copies button text).
        let all_tracks_label = self.tr(self.t().all_tracks);
        let open_tip = self.tr(self.t().open_playlist_tip);
        header_row(self.is_rtl(), ui, |ui| {
            sr_label(
                ui.label(
                    egui::RichText::new(self.tr(self.t().playlists))
                        .size(11.5)
                        .strong()
                        .color(ACCENT),
                ),
                self.t().playlists,
            );
            // No empty-state hint here: it squeezed the chip row
            // until even "All tracks" was half-hidden (the side
            // Playlists panel and the Playlists tab carry the hint).
            // Reserve room for the trailing create "+" so creating a
            // playlist never requires hunting down the side column.
            let chips_width = (ui.available_width() - 48.0).max(80.0);
            egui::ScrollArea::horizontal()
                .id_salt("playlist-chips")
                .max_width(chips_width)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // "All tracks" chip, then one per playlist.
                        let mut clicked: Option<Option<String>> = None;
                        let all_open = self.open_playlist.is_none();
                        if toggle_button(ui, &all_tracks_label, all_open, &open_tip).clicked()
                            && !all_open
                        {
                            clicked = Some(None);
                        }
                        for playlist in &self.playlists {
                            let is_open =
                                self.open_playlist.as_deref() == Some(playlist.id.as_str());
                            let label = format!(
                                "{} ({})",
                                display_truncated(&playlist.name, 30),
                                playlist.tracks.len()
                            );
                            if toggle_button(ui, &label, is_open, &open_tip).clicked() && !is_open {
                                clicked = Some(Some(playlist.id.clone()));
                            }
                        }
                        if let Some(id) = clicked {
                            if id.is_none() {
                                self.filter_mode = FilterMode::All;
                                self.filter_dirty = true;
                            }
                            self.open_playlist = id;
                            self.mark_dirty();
                        }
                    });
                });
            if sr_button(
                ui.add(
                    egui::Button::new(egui::RichText::new("+").size(15.0).strong().color(ACCENT))
                        .fill(ACCENT_TINT)
                        .stroke(egui::Stroke::new(1.0_f32, ACCENT_STRONG))
                        .rounding(egui::Rounding::same(10.0))
                        .min_size(egui::vec2(36.0, 36.0)),
                ),
                self.t().create_playlist_tip,
            )
            .on_hover_text(self.tr(self.t().create_playlist_tip))
            .clicked()
            {
                let name = std::mem::take(&mut self.new_playlist_name);
                self.create_playlist(&name);
                self.message = self.pick(
                    "Playlist created. Add music to it.".to_string(),
                    "لیست پخش ساخته شد. به آن موسیقی اضافه کن.".to_string(),
                );
            }
        });
    }

    /// Main view for one open playlist: its tracks, play/shuffle, add and
    /// remove tracks, export/delete, and a clear way back to the library.
    fn playlist_view_panel(&mut self, ui: &mut egui::Ui) {
        let mut actions: Vec<Action> = Vec::new();
        let mut back = false;
        panel_frame().show(ui, |ui| {
            ui.set_min_height(ui.available_height());
            self.playlist_chips(ui);
            ui.add_space(8.0);
            // Borrow, never clone: cloning the open playlist copied
            // every SavedTrack (a Vec allocation + three Arc bumps
            // per track) on every frame -- ~480 KB of churn per
            // frame for a 10k-track playlist. Actions are deferred
            // until after the panel, so nothing mutates it here.
            let Some(playlist) = self
                .playlists
                .iter()
                .find(|p| Some(&p.id) == self.open_playlist.as_ref())
            else {
                back = true;
                return;
            };
            // Cached missing count (refreshed off-thread by the
            // playlists panel at most every 5 s): stat-ing every
            // track on the UI thread froze large playlists. Before
            // the first sweep lands the header simply shows no
            // missing count for a frame or two.
            let missing = self
                .missing_cache
                .as_ref()
                .and_then(|(_, cached)| {
                    cached
                        .iter()
                        .find(|(id, count, _)| {
                            id == &playlist.id && *count == playlist.tracks.len()
                        })
                        .map(|c| c.2)
                })
                .unwrap_or(0);
            header_row(self.is_rtl(), ui, |ui| {
                if chip_button(ui, self.tr(self.t().back_to_library), false).clicked() {
                    back = true;
                }
                // Reserve the trailing meta label so a long name
                // wraps/truncates instead of overlapping it.
                self.title_block_reserved(
                    ui,
                    self.tr(self.t().playlists),
                    display_truncated(&playlist.name, 36).into_owned(),
                    22.0,
                    150.0,
                );
                ui.with_layout(self.trailing_layout(), |ui| {
                    let meta = if missing > 0 {
                        self.pick_lazy(
                            || {
                                format!(
                                    "{} song{} · {missing} not found",
                                    playlist.tracks.len(),
                                    if playlist.tracks.len() == 1 { "" } else { "s" }
                                )
                            },
                            || format!("{} آهنگ · {missing} پیدا نشد", playlist.tracks.len()),
                        )
                    } else {
                        self.pick_lazy(
                            || {
                                format!(
                                    "{} song{}",
                                    playlist.tracks.len(),
                                    if playlist.tracks.len() == 1 { "" } else { "s" }
                                )
                            },
                            || format!("{} آهنگ", playlist.tracks.len()),
                        )
                    };
                    sr_label(
                        ui.label(egui::RichText::new(meta.as_str()).size(11.0).color(MUTED)),
                        &meta,
                    );
                });
            });
            ui.add_space(6.0);
            // Wrapped so long Persian labels never clip on narrow
            // windows; mirrored so Play sits at the reading start.
            wrapped_row(self.is_rtl(), ui, |ui| {
                if sr_button(
                    ui.add(
                        egui::Button::new(
                            egui::RichText::new(self.tr(self.t().play))
                                .color(ON_ACCENT)
                                .strong(),
                        )
                        .fill(ACCENT)
                        .rounding(egui::Rounding::same(10.0))
                        .min_size(egui::vec2(72.0, 36.0)),
                    ),
                    self.t().play,
                )
                .clicked()
                {
                    actions.push(Action::PlayPlaylist(playlist.id.clone(), false));
                }
                if chip_button(ui, self.tr(self.t().shuffle), false).clicked() {
                    actions.push(Action::PlayPlaylist(playlist.id.clone(), true));
                }
                if chip_button(ui, self.tr(self.t().add_music_btn), false)
                    .on_hover_text(self.tr(self.t().add_music_tip))
                    .clicked()
                {
                    actions.push(Action::AddMusicToPlaylist(playlist.id.clone()));
                }
                if chip_button(ui, self.tr(self.t().export), false)
                    .on_hover_text(self.tr(self.t().export_tip))
                    .clicked()
                {
                    actions.push(Action::ExportPlaylist(playlist.id.clone()));
                }
                if chip_button(ui, self.tr(self.t().rename), false)
                    .on_hover_text(self.tr(self.t().rename_playlist_tip))
                    .clicked()
                {
                    actions.push(Action::RenamePlaylist(playlist.id.clone()));
                }
                let confirming = self.delete_confirm.as_ref().map(|(id, _)| id.as_str())
                    == Some(playlist.id.as_str());
                if sr_button(
                    ui.add(
                        egui::Button::new(
                            egui::RichText::new(if confirming {
                                self.tr(self.t().delete_confirm)
                            } else {
                                self.tr(self.t().delete)
                            })
                            .size(11.5)
                            .color(if confirming {
                                DANGER
                            } else {
                                MUTED
                            }),
                        )
                        .fill(SURFACE_RAISED)
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            if confirming { DANGER } else { LINE },
                        ))
                        .rounding(egui::Rounding::same(10.0))
                        .min_size(egui::vec2(0.0, 36.0)),
                    ),
                    &format!("{}: {}", self.t().delete_playlist_tip, playlist.name),
                )
                .on_hover_text(self.tr(self.t().delete_playlist_tip))
                .clicked()
                {
                    actions.push(Action::DeletePlaylist(playlist.id.clone()));
                }
            });
            ui.add_space(8.0);
            if playlist.tracks.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    sr_label(
                        ui.label(
                            egui::RichText::new(self.tr(self.t().playlist_empty_hint))
                                .size(13.0)
                                .color(MUTED),
                        ),
                        self.t().playlist_empty_hint,
                    );
                    ui.add_space(8.0);
                    if sr_button(
                        ui.add(
                            egui::Button::new(
                                egui::RichText::new(self.tr(self.t().add_music_btn))
                                    .color(ON_ACCENT)
                                    .strong(),
                            )
                            .fill(ACCENT)
                            .rounding(egui::Rounding::same(11.0))
                            .min_size(egui::vec2(0.0, 40.0)),
                        ),
                        self.t().add_music_btn,
                    )
                    .clicked()
                    {
                        actions.push(Action::AddMusicToPlaylist(playlist.id.clone()));
                    }
                });
            } else {
                let row_height = 52.0;
                let count = playlist.tracks.len();
                let current = &self.current;
                // The cached missing count says every file exists
                // (refreshed at most 5 s ago): skip a stat syscall
                // per visible row per frame. A file deleted inside
                // that window still fails gracefully on play.
                let assume_exists = missing == 0;
                let cover_cache = &self.cover_cache;
                let play_tip = self.tr(self.t().play_track_tip);
                let now_label = self.tr(self.t().now_playing);
                let missing_tip = self.tr(self.t().file_not_found_tip);
                let remove_tip = self.tr(self.t().remove_from_playlist_tip);
                let move_up_tip = self.tr(self.t().move_up_tip);
                let move_down_tip = self.tr(self.t().move_down_tip);
                egui::ScrollArea::vertical()
                    .id_salt("playlist-view-list")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_height, count, |ui, range| {
                        for row in range {
                            let saved = &playlist.tracks[row];
                            let path = &saved.path;
                            let exists = assume_exists || path.is_file();
                            let is_current = current.as_ref() == Some(path);
                            ui.horizontal(|ui| {
                                ui.set_height(row_height - 4.0);
                                ui.add_sized(
                                    [26.0, 20.0],
                                    egui::Label::new(
                                        egui::RichText::new(format!("{}", row + 1))
                                            .size(11.0)
                                            .color(if is_current { ACCENT } else { QUIET }),
                                    ),
                                );
                                // Reserve the move up/down + remove buttons.
                                let width = (ui.available_width() - 144.0).max(100.0);
                                // Missing file: hover-only, so the row
                                // leaves the Tab order and reports
                                // disabled to assistive tech instead of
                                // a button that silently does nothing.
                                let (rect, response) = ui.allocate_exact_size(
                                    egui::vec2(width, row_height - 6.0),
                                    if exists {
                                        egui::Sense::click()
                                    } else {
                                        egui::Sense::hover()
                                    },
                                );
                                let painter = ui.painter();
                                painter.rect_filled(
                                    rect,
                                    egui::Rounding::same(13.0),
                                    if is_current {
                                        ACCENT_TINT
                                    } else if response.hovered() && exists {
                                        egui::Color32::from_rgb(0x24, 0x23, 0x33)
                                    } else {
                                        egui::Color32::from_rgb(0x20, 0x1f, 0x2b)
                                    },
                                );
                                if is_current {
                                    painter.rect_stroke(
                                        rect,
                                        egui::Rounding::same(13.0),
                                        egui::Stroke::new(1.0_f32, ACCENT_STRONG),
                                    );
                                }
                                let icon_rect = egui::Rect::from_center_size(
                                    egui::pos2(rect.left() + 27.0, rect.center().y),
                                    egui::vec2(38.0, 38.0),
                                );
                                // Cached art (playing/recent tracks
                                // only — rows never trigger probing)
                                // replaces the note tile when present.
                                match cover_cache.peek(path).and_then(|cached| cached.as_ref()) {
                                    Some(cover) => paint_cover(painter, icon_rect, 11.0, cover),
                                    None => {
                                        painter.rect_filled(
                                            icon_rect,
                                            egui::Rounding::same(11.0),
                                            if is_current {
                                                ACCENT_STRONG
                                            } else {
                                                egui::Color32::from_rgb(0x30, 0x2c, 0x44)
                                            },
                                        );
                                        draw_music_note(
                                            painter,
                                            icon_rect.center(),
                                            11.0,
                                            if is_current { TEXT } else { ACCENT },
                                        );
                                    }
                                }
                                let max_chars = ((width - 84.0) / 7.0).max(8.0) as usize;
                                let rtl_title = i18n::contains_arabic_script(&saved.title);
                                let (text_x, text_align) = if rtl_title {
                                    (rect.right() - 14.0, egui::Align2::RIGHT_CENTER)
                                } else {
                                    (rect.left() + 56.0, egui::Align2::LEFT_CENTER)
                                };
                                painter.text(
                                    egui::pos2(text_x, rect.center().y - 9.0),
                                    text_align,
                                    display_truncated(&saved.title, max_chars),
                                    egui::FontId::proportional(13.0),
                                    if !exists {
                                        QUIET
                                    } else if is_current {
                                        ACCENT
                                    } else {
                                        TEXT
                                    },
                                );
                                painter.text(
                                    egui::pos2(text_x, rect.center().y + 10.0),
                                    text_align,
                                    display_truncated(&saved.artist, max_chars),
                                    egui::FontId::proportional(10.5),
                                    MUTED,
                                );
                                focus_ring(ui, &response, 13.0);
                                // Lazy like sr_button: the label is
                                // only built if egui asks for it.
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        exists,
                                        sr_text(&format!(
                                            "{} — {}{}{}",
                                            saved.title,
                                            saved.artist,
                                            if is_current {
                                                format!(" · {now_label}")
                                            } else {
                                                String::new()
                                            },
                                            if exists {
                                                String::new()
                                            } else {
                                                format!(" · {missing_tip}")
                                            }
                                        )),
                                    )
                                });
                                if exists && response.clicked() {
                                    actions.push(Action::PlayPlaylistTrack(
                                        playlist.id.clone(),
                                        path.clone(),
                                    ));
                                }
                                response.on_hover_text(if exists {
                                    play_tip.clone()
                                } else {
                                    missing_tip.clone()
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if sr_button(
                                            ui.add(
                                                egui::Button::new(
                                                    egui::RichText::new("×").color(MUTED),
                                                )
                                                .frame(false)
                                                .min_size(egui::vec2(36.0, 36.0)),
                                            ),
                                            &format!("{remove_tip}: {}", saved.title),
                                        )
                                        .on_hover_text(remove_tip.clone())
                                        .clicked()
                                        {
                                            actions.push(Action::RemoveFromPlaylist(
                                                playlist.id.clone(),
                                                row,
                                            ));
                                        }
                                        // Reorder: real focusable buttons
                                        // (Tab + Space/Enter works), dimmed
                                        // and disabled at the edges.
                                        let can_down = row + 1 < count;
                                        if ui
                                            .add_enabled_ui(can_down, |ui| {
                                                icon_button_sized(
                                                    ui,
                                                    Icon::Down,
                                                    can_down,
                                                    move_down_tip.clone(),
                                                    36.0,
                                                )
                                            })
                                            .inner
                                            .clicked()
                                        {
                                            actions.push(Action::MoveInPlaylist(
                                                playlist.id.clone(),
                                                row,
                                                1,
                                            ));
                                        }
                                        let can_up = row > 0;
                                        if ui
                                            .add_enabled_ui(can_up, |ui| {
                                                icon_button_sized(
                                                    ui,
                                                    Icon::Up,
                                                    can_up,
                                                    move_up_tip.clone(),
                                                    36.0,
                                                )
                                            })
                                            .inner
                                            .clicked()
                                        {
                                            actions.push(Action::MoveInPlaylist(
                                                playlist.id.clone(),
                                                row,
                                                -1,
                                            ));
                                        }
                                    },
                                );
                            });
                        }
                    });
            }
        });
        if back {
            self.open_playlist = None;
            self.mark_dirty();
        }
        for action in actions {
            self.apply_action(action);
        }
    }

    /// Playlists tab: every playlist as a clear, clickable card.
    fn playlists_overview_panel(&mut self, ui: &mut egui::Ui) {
        let mut actions: Vec<Action> = Vec::new();
        let mut open_id: Option<String> = None;
        let mut back_to_all = false;
        panel_frame().show(ui, |ui| {
            ui.set_min_height(ui.available_height());
            header_row(self.is_rtl(), ui, |ui| {
                self.title_block(
                    ui,
                    self.tr(self.t().made_by_you),
                    self.tr(self.t().playlists),
                    22.0,
                );
                ui.with_layout(self.trailing_layout(), |ui| {
                    if chip_button(ui, self.tr(self.t().back_to_library), false).clicked() {
                        back_to_all = true;
                    }
                });
            });
            ui.add_space(8.0);
            self.playlist_chips(ui);
            ui.add_space(10.0);
            if self.playlists.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    sr_label(
                        ui.label(
                            egui::RichText::new(self.tr(self.t().no_playlists_hint))
                                .size(13.0)
                                .color(MUTED),
                        ),
                        self.t().no_playlists_hint,
                    );
                });
                return;
            }
            // Borrow playlists in place (no id/name snapshot clones
            // per frame) and shape the repeated card labels once.
            let open_tip = self.tr(self.t().open_playlist_tip);
            let open_label = self.tr(self.t().open_playlist);
            let play_label = self.tr(self.t().play);
            let add_label = self.tr(self.t().add_music_btn);
            let rename_label = self.tr(self.t().rename);
            let rename_tip = self.tr(self.t().rename_playlist_tip);
            egui::ScrollArea::vertical()
                .id_salt("playlists-overview")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let art_colors = [
                        egui::Color32::from_rgb(0x66, 0x52, 0xa1),
                        egui::Color32::from_rgb(0x34, 0x8e, 0x81),
                        egui::Color32::from_rgb(0xbb, 0x65, 0x84),
                        egui::Color32::from_rgb(0xbd, 0x8d, 0x4c),
                    ];
                    for (index, playlist) in self.playlists.iter().enumerate() {
                        let (id, name, count) =
                            (&playlist.id, &playlist.name, playlist.tracks.len());
                        let card = egui::Frame::default()
                            .fill(SURFACE_RAISED)
                            .rounding(egui::Rounding::same(15.0))
                            .stroke(egui::Stroke::new(1.0_f32, LINE))
                            .inner_margin(egui::Margin::same(14.0));
                        card.show(ui, |ui| {
                            // Mirrored header (art at reading start);
                            // actions go on their own wrapped row
                            // below — four chips beside the name
                            // overflowed narrow / Persian cards.
                            header_row(self.is_rtl(), ui, |ui| {
                                let (rect, art_response) = ui.allocate_exact_size(
                                    egui::vec2(44.0, 44.0),
                                    egui::Sense::click(),
                                );
                                ui.painter().rect_filled(
                                    rect,
                                    egui::Rounding::same(12.0),
                                    art_colors[index % art_colors.len()],
                                );
                                draw_music_note(ui.painter(), rect.center(), 13.0, TEXT);
                                focus_ring(ui, &art_response, 12.0);
                                if sr_button(art_response, name).clicked() {
                                    open_id = Some(id.clone());
                                }
                                let name_width = (ui.available_width() - 8.0).max(60.0);
                                ui.vertical(|ui| {
                                    ui.set_max_width(name_width);
                                    if sr_button(
                                        ui.add(
                                            egui::Button::new(
                                                egui::RichText::new(display_truncated(name, 34))
                                                    .size(15.0)
                                                    .strong()
                                                    .color(TEXT),
                                            )
                                            .frame(false)
                                            .wrap_mode(egui::TextWrapMode::Truncate),
                                        ),
                                        name,
                                    )
                                    .on_hover_text(&open_tip)
                                    .clicked()
                                    {
                                        open_id = Some(id.clone());
                                    }
                                    let count_label = self.pick_lazy(
                                        || {
                                            format!(
                                                "{count} song{}",
                                                if count == 1 { "" } else { "s" }
                                            )
                                        },
                                        || format!("{count} آهنگ"),
                                    );
                                    sr_label(
                                        ui.label(
                                            egui::RichText::new(count_label.as_str())
                                                .size(11.0)
                                                .color(MUTED),
                                        ),
                                        &count_label,
                                    );
                                });
                            });
                            ui.add_space(8.0);
                            wrapped_row(self.is_rtl(), ui, |ui| {
                                if sr_button(
                                    ui.add(
                                        egui::Button::new(
                                            egui::RichText::new(&open_label)
                                                .color(ON_ACCENT)
                                                .strong(),
                                        )
                                        .fill(ACCENT)
                                        .rounding(egui::Rounding::same(10.0))
                                        .min_size(egui::vec2(0.0, 36.0)),
                                    ),
                                    self.t().open_playlist,
                                )
                                .clicked()
                                {
                                    open_id = Some(id.clone());
                                }
                                if chip_button(ui, &play_label, false).clicked() {
                                    actions.push(Action::PlayPlaylist(id.clone(), false));
                                }
                                if chip_button(ui, &add_label, false).clicked() {
                                    actions.push(Action::AddMusicToPlaylist(id.clone()));
                                }
                                if chip_button(ui, &rename_label, false)
                                    .on_hover_text(&rename_tip)
                                    .clicked()
                                {
                                    actions.push(Action::RenamePlaylist(id.clone()));
                                }
                            });
                        });
                        ui.add_space(8.0);
                    }
                });
        });
        if back_to_all {
            self.filter_mode = FilterMode::All;
            self.filter_dirty = true;
        }
        if let Some(id) = open_id {
            self.open_playlist = Some(id);
            self.mark_dirty();
        }
        for action in actions {
            self.apply_action(action);
        }
    }

    fn playlists_panel(&mut self, ui: &mut egui::Ui) {
        let mut actions: Vec<Action> = Vec::new();
        let mut import_m3u = false;
        let mut open_id: Option<Option<String>> = None;
        panel_frame().show(ui, |ui| {
            header_row(self.is_rtl(), ui, |ui| {
                // Reserve the trailing "+" (32) and Import chip
                // (label + padding) plus row spacing.
                let import_label = self.tr(self.t().import_m3u);
                let reserve = ui
                    .painter()
                    .layout_no_wrap(import_label.clone(), egui::FontId::proportional(11.5), TEXT)
                    .size()
                    .x
                    + 74.0;
                self.title_block_reserved(
                    ui,
                    self.tr(self.t().made_by_you),
                    self.tr(self.t().playlists),
                    17.0,
                    reserve,
                );
                ui.with_layout(self.trailing_layout(), |ui| {
                    if sr_button(
                        ui.add(
                            egui::Button::new(
                                egui::RichText::new("+").size(15.0).strong().color(ACCENT),
                            )
                            .fill(ACCENT_TINT)
                            .stroke(egui::Stroke::new(1.0_f32, ACCENT_STRONG))
                            .rounding(egui::Rounding::same(10.0))
                            .min_size(egui::vec2(36.0, 36.0)),
                        ),
                        self.t().create_playlist_tip,
                    )
                    .on_hover_text(self.tr(self.t().create_playlist_tip))
                    .clicked()
                    {
                        let name = std::mem::take(&mut self.new_playlist_name);
                        self.create_playlist(&name);
                        self.message = self.pick(
                            "Playlist created. Add music to it.".to_string(),
                            "لیست پخش ساخته شد. به آن موسیقی اضافه کن.".to_string(),
                        );
                    }
                    if chip_button(ui, import_label, false)
                        .on_hover_text(self.tr(self.t().import_m3u_tip))
                        .clicked()
                    {
                        import_m3u = true;
                    }
                });
            });
            sr_label(
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(self.tr(self.t().playlists_note))
                            .size(10.5)
                            .color(MUTED),
                    )
                    .wrap(),
                ),
                self.t().playlists_note,
            );
            ui.horizontal(|ui| {
                let name_hint = self.tr(self.t().new_playlist_name);
                let rtl = self.is_rtl();
                let edit = egui::TextEdit::singleline(&mut self.new_playlist_name)
                    .id(text_field_id("new-playlist"))
                    .hint_text(name_hint)
                    .horizontal_align(if rtl {
                        egui::Align::RIGHT
                    } else {
                        egui::Align::LEFT
                    })
                    .desired_width((ui.available_width() - 92.0).max(110.0));
                let response = ui.add(edit);
                let response = sr_text_edit(
                    response,
                    self.t().new_playlist_name,
                    &self.new_playlist_name,
                );
                let create_clicked = sr_button(
                    ui.add(
                        egui::Button::new(self.tr(self.t().create))
                            .fill(SURFACE_RAISED)
                            .stroke(egui::Stroke::new(1.0_f32, LINE))
                            .rounding(egui::Rounding::same(10.0))
                            .min_size(egui::vec2(0.0, 36.0)),
                    ),
                    self.t().create,
                )
                .clicked();
                if create_clicked
                    || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    let name = std::mem::take(&mut self.new_playlist_name);
                    self.create_playlist(&name);
                    self.message = self.pick(
                        "Playlist created. Add music to it.".to_string(),
                        "لیست پخش ساخته شد. به آن موسیقی اضافه کن.".to_string(),
                    );
                }
            });

            ui.add_space(8.0);
            if self.playlists.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    sr_label(
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(self.tr(self.t().no_playlists_hint))
                                    .size(11.5)
                                    .color(MUTED),
                            )
                            .wrap(),
                        ),
                        self.t().no_playlists_hint,
                    );
                    ui.add_space(8.0);
                });
            }

            // Missing counts are cached and refreshed at most every
            // 5 s by the background sweep (stat-ing every track file
            // on the UI thread hitched playback on large libraries;
            // the stale counts stay on screen until fresh ones land
            // and wake the UI). Staleness is checked by borrowing,
            // and the cards below borrow playlists in place: no
            // signature or snapshot Vec of cloned ids/names per frame.
            let cache_stale = match &self.missing_cache {
                Some((at, cached)) => {
                    at.elapsed() > Duration::from_secs(5)
                        || cached.len() != self.playlists.len()
                        || cached
                            .iter()
                            .zip(&self.playlists)
                            .any(|((id, count, _), playlist)| {
                                id != &playlist.id || *count != playlist.tracks.len()
                            })
                }
                None => true,
            };
            if cache_stale
                && !self.missing_in_flight
                && self
                    .missing_retry_after
                    .map(|at| Instant::now() >= at)
                    .unwrap_or(true)
            {
                self.dispatch_missing_refresh();
            }
            // Repeated card labels, shaped once per frame instead
            // of once per playlist card.
            let open_tip = self.tr(self.t().open_playlist_tip);
            let delete_tip = self.tr(self.t().delete_playlist_tip);
            let delete_confirm_label = self.tr(self.t().delete_confirm);
            let viewing_label = self.tr(self.t().viewing);
            let open_label = self.tr(self.t().open_playlist);
            let play_label = self.tr(self.t().play);
            let shuffle_label = self.tr(self.t().shuffle);
            let add_label = self.tr(self.t().add_music_btn);
            let add_tip = self.tr(self.t().add_music_tip);
            let export_label = self.tr(self.t().export);
            let export_tip = self.tr(self.t().export_tip);
            let rename_label = self.tr(self.t().rename);
            let rename_tip = self.tr(self.t().rename_playlist_tip);
            // Deferred: adding the selection mutates playlists, so
            // it cannot run while a card borrows one.
            let mut add_selected_to: Option<String> = None;
            let art_colors = [
                egui::Color32::from_rgb(0x66, 0x52, 0xa1),
                egui::Color32::from_rgb(0x34, 0x8e, 0x81),
                egui::Color32::from_rgb(0xbb, 0x65, 0x84),
                egui::Color32::from_rgb(0xbd, 0x8d, 0x4c),
            ];
            for index in 0..self.playlists.len() {
                let playlist = &self.playlists[index];
                let (id, name, count) = (&playlist.id, &playlist.name, playlist.tracks.len());
                // Cache rows align with playlists by construction
                // (refreshed above whenever they diverge).
                let missing = self
                    .missing_cache
                    .as_ref()
                    .and_then(|(_, cached)| cached.get(index))
                    .map(|c| c.2)
                    .unwrap_or(0);
                let is_open = self.open_playlist.as_deref() == Some(id.as_str());
                let card = egui::Frame::default()
                    .fill(if is_open {
                        egui::Color32::from_rgba_unmultiplied(0xb4, 0x9b, 0xff, 26)
                    } else {
                        SURFACE_RAISED
                    })
                    .rounding(egui::Rounding::same(13.0))
                    .stroke(egui::Stroke::new(
                        if is_open { 1.5_f32 } else { 1.0_f32 },
                        if is_open { ACCENT } else { LINE },
                    ))
                    .inner_margin(egui::Margin::same(11.0));
                card.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, art_response) =
                            ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::click());
                        ui.painter().rect_filled(
                            rect,
                            egui::Rounding::same(11.0),
                            art_colors[index % art_colors.len()],
                        );
                        draw_music_note(ui.painter(), rect.center(), 11.0, TEXT);
                        focus_ring(ui, &art_response, 11.0);
                        if sr_button(art_response, name)
                            .on_hover_text(&open_tip)
                            .clicked()
                        {
                            open_id = Some(Some(id.clone()));
                        }
                        // Cap the name column to what is left after
                        // the art tile and the delete button, so a
                        // long playlist name truncates instead of
                        // widening the side column.
                        let name_width = (ui.available_width() - 46.0).max(60.0);
                        ui.vertical(|ui| {
                            ui.set_max_width(name_width);
                            // The playlist name itself is a button that opens it.
                            if sr_button(
                                ui.add(
                                    egui::Button::new(
                                        egui::RichText::new(display_truncated(name, 26))
                                            .size(12.5)
                                            .strong()
                                            .color(if is_open { ACCENT } else { TEXT }),
                                    )
                                    .frame(false)
                                    .wrap_mode(egui::TextWrapMode::Truncate),
                                ),
                                name,
                            )
                            .on_hover_text(&open_tip)
                            .clicked()
                            {
                                open_id = Some(Some(id.clone()));
                            }
                            let meta = if missing > 0 {
                                self.pick_lazy(
                                    || {
                                        format!(
                                            "{count} song{} · {missing} not found",
                                            if count == 1 { "" } else { "s" }
                                        )
                                    },
                                    || format!("{count} آهنگ · {missing} پیدا نشد"),
                                )
                            } else {
                                self.pick_lazy(
                                    || format!("{count} song{}", if count == 1 { "" } else { "s" }),
                                    || format!("{count} آهنگ"),
                                )
                            };
                            sr_label(
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(meta.as_str()).size(10.0).color(MUTED),
                                    )
                                    .wrap_mode(egui::TextWrapMode::Truncate),
                                ),
                                &meta,
                            );
                        });
                        ui.with_layout(self.trailing_layout(), |ui| {
                            let confirming =
                                self.delete_confirm.as_ref().map(|(cid, _)| cid.as_str())
                                    == Some(id.as_str());
                            if sr_button(
                                ui.add(
                                    egui::Button::new(
                                        egui::RichText::new(if confirming {
                                            delete_confirm_label.as_str()
                                        } else {
                                            "×"
                                        })
                                        .color(if confirming { DANGER } else { MUTED }),
                                    )
                                    .frame(false)
                                    .min_size(egui::vec2(40.0, 40.0)),
                                ),
                                &format!("{}: {name}", self.t().delete_playlist_tip),
                            )
                            .on_hover_text(&delete_tip)
                            .clicked()
                            {
                                actions.push(Action::DeletePlaylist(id.clone()));
                            }
                        });
                    });
                    ui.add_space(6.0);
                    wrapped_row(self.is_rtl(), ui, |ui| {
                        // Open / Viewing: the obvious way into the playlist.
                        let open_label = if is_open { &viewing_label } else { &open_label };
                        if toggle_button(ui, open_label, is_open, &open_tip).clicked() && !is_open {
                            open_id = Some(Some(id.clone()));
                        }
                        if chip_button(ui, &play_label, false).clicked() {
                            actions.push(Action::PlayPlaylist(id.clone(), false));
                        }
                        if chip_button(ui, &shuffle_label, false).clicked() {
                            actions.push(Action::PlayPlaylist(id.clone(), true));
                        }
                        if chip_button(ui, &add_label, false)
                            .on_hover_text(&add_tip)
                            .clicked()
                        {
                            if self.selected.is_empty() {
                                actions.push(Action::AddMusicToPlaylist(id.clone()));
                            } else {
                                add_selected_to = Some(id.clone());
                            }
                        }
                        if chip_button(ui, &export_label, false)
                            .on_hover_text(&export_tip)
                            .clicked()
                        {
                            actions.push(Action::ExportPlaylist(id.clone()));
                        }
                        if chip_button(ui, &rename_label, false)
                            .on_hover_text(&rename_tip)
                            .clicked()
                        {
                            actions.push(Action::RenamePlaylist(id.clone()));
                        }
                    });
                });
                ui.add_space(8.0);
            }
            if let Some(id) = add_selected_to {
                // Library order, not HashSet iteration order: the
                // playlist must receive the tracks in the order the
                // library shows them.
                let order: Vec<SharedPath> = self.tracks.iter().map(|t| t.path.clone()).collect();
                let paths = core::ordered_selection(&order, &self.selected);
                self.add_paths_to_playlist(&id, &paths);
                self.selected.clear();
            }
        });
        if let Some(id) = open_id {
            self.open_playlist = id;
            self.mark_dirty();
        }
        if import_m3u {
            self.import_playlist_m3u();
        }
        for action in actions {
            self.apply_action(action);
        }
    }

    /// Play-queue window: the exact queue order (shuffled order
    /// included), current track highlighted, "up next" marked,
    /// click a row to jump to that exact queue position. Virtualized
    /// rows, so a 10k queue costs only the visible rows.
    fn queue_window(&mut self, ctx: &egui::Context) {
        if !self.show_queue {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape))
            && self.rename_dialog.is_none()
            && self.add_dialog.is_none()
        {
            self.show_queue = false;
            return;
        }
        let mut open = true;
        let mut jump_to: Option<usize> = None;
        let title = format!("{} ({})", self.tr(self.t().queue), self.queue.len());
        let empty_label = self.tr(self.t().queue_empty);
        let now_label = self.tr(self.t().now_playing);
        let next_label = self.tr(self.t().up_next);
        let play_tip = self.tr(self.t().play_track_tip);
        let next_pos = core::next_queue_index(self.queue.len(), self.queue_pos, self.repeat);
        // Borrow the queue: cloning it copied every SharedPath
        // handle (80 KB + 10k Arc bumps at 10k tracks) per frame
        // while the window was open. Jumps apply after it closes.
        let queue = &self.queue;
        let queue_pos = self.queue_pos;
        let scroll_pending = std::mem::take(&mut self.queue_scroll_pending);
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(380.0)
            .default_height(420.0)
            .default_pos(dialog_pos(ctx, egui::vec2(380.0, 460.0)))
            .max_width((ctx.screen_rect().width() - 24.0).max(260.0))
            .max_height((ctx.screen_rect().height() - 24.0).max(260.0))
            .show(ctx, |ui| {
                if queue.is_empty() {
                    sr_label(
                        ui.label(
                            egui::RichText::new(empty_label.as_str())
                                .size(12.0)
                                .color(MUTED),
                        ),
                        &empty_label,
                    );
                    return;
                }
                let row_height = 44.0;
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt("queue-list")
                    .auto_shrink([false, false]);
                if scroll_pending {
                    // Open scrolled to the playing track (one frame;
                    // afterwards the user scrolls freely).
                    scroll = scroll.scroll_offset(egui::vec2(
                        0.0,
                        (queue_pos as f32 * row_height - row_height).max(0.0),
                    ));
                }
                scroll.show_rows(ui, row_height, queue.len(), |ui, range| {
                    for row in range {
                        let path = &queue[row];
                        // Logical order kept: truncation must cut
                        // the end of the name, not (after shaping)
                        // its Persian beginning.
                        let (track_title, artist, duration) = match self.track_by_path(path) {
                            Some(track) => (
                                std::borrow::Cow::Borrowed(&*track.title),
                                std::borrow::Cow::Borrowed(&*track.artist),
                                track.duration,
                            ),
                            None => {
                                let stem = path
                                    .file_stem()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                let (artist, title) = core::split_artist_title(&stem);
                                (title.into(), artist.into(), None)
                            }
                        };
                        let marker = if row == queue_pos {
                            format!(" · {now_label}")
                        } else if Some(row) == next_pos {
                            format!(" · {next_label}")
                        } else {
                            String::new()
                        };
                        let duration = duration
                            .map(|d| format!("  {}", core::format_time(d)))
                            .unwrap_or_default();
                        let label = format!(
                            "{}. {} — {}{}{}",
                            row + 1,
                            display_truncated(&track_title, 34),
                            display_truncated(&artist, 24),
                            marker,
                            duration
                        );
                        let is_current = row == queue_pos;
                        let button = egui::Button::new(
                            egui::RichText::new(label).size(12.0).color(if is_current {
                                ACCENT
                            } else {
                                TEXT
                            }),
                        )
                        .fill(if is_current {
                            ACCENT_TINT
                        } else {
                            SURFACE_RAISED
                        })
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            if is_current { ACCENT_STRONG } else { LINE },
                        ))
                        .rounding(egui::Rounding::same(10.0))
                        .wrap_mode(egui::TextWrapMode::Truncate)
                        .min_size(egui::vec2(ui.available_width(), row_height - 6.0));
                        if sr_button(
                            ui.add(button),
                            &format!("{}. {} — {}{}", row + 1, track_title, artist, marker),
                        )
                        .on_hover_text(play_tip.clone())
                        .clicked()
                        {
                            jump_to = Some(row);
                        }
                    }
                });
            });
        if !open {
            self.show_queue = false;
        }
        if let Some(row) = jump_to {
            if row == self.queue_pos && self.current.is_some() {
                // The now-playing row: resume when paused/stopped
                // (its tooltip promises Play); a click while it is
                // already playing must not restart it by accident.
                if self.state != PlayState::Playing {
                    self.toggle_play();
                }
            } else if let Some(path) = self.queue.get(row).cloned() {
                self.end_failures = 0;
                let queue = self.queue.clone();
                self.start_track_at(&path, queue, row, true);
            }
        }
    }

    /// Rename dialog: draft name, Enter/Save applies, Cancel/close
    /// discards. Empty (whitespace-only) names cannot be saved.
    fn rename_dialog_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.rename_dialog.take() else {
            return;
        };
        let mut open = true;
        let mut save = false;
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let title = self.tr(self.t().rename_playlist);
        let hint = self.tr(self.t().playlist_name);
        let save_label = self.tr(self.t().save);
        let cancel_label = self.tr(self.t().cancel);
        let rtl = self.is_rtl();
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(340.0)
            .default_pos(dialog_pos(ctx, egui::vec2(340.0, 180.0)))
            .max_width((ctx.screen_rect().width() - 24.0).max(260.0))
            .show(ctx, |ui| {
                let edit = egui::TextEdit::singleline(&mut dialog.draft)
                    .id(text_field_id("rename-playlist"))
                    .hint_text(hint.clone())
                    .horizontal_align(if rtl {
                        egui::Align::RIGHT
                    } else {
                        egui::Align::LEFT
                    })
                    .desired_width(ui.available_width());
                let response = ui.add(edit);
                let response = sr_text_edit(response, &hint, &dialog.draft);
                if dialog.focus_pending {
                    response.request_focus();
                    dialog.focus_pending = false;
                }
                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    save = true;
                }
                ui.add_space(8.0);
                header_row(rtl, ui, |ui| {
                    // Invisible-only drafts (ZWNJ/NBSP) are blank to
                    // clean_playlist_name; saving one silently closed
                    // the dialog and discarded the draft.
                    let can_save = !core::is_effectively_blank(&dialog.draft);
                    if sr_button(
                        ui.add_enabled(
                            can_save,
                            egui::Button::new(
                                egui::RichText::new(save_label.clone())
                                    .color(ON_ACCENT)
                                    .strong(),
                            )
                            .fill(ACCENT)
                            .rounding(egui::Rounding::same(10.0))
                            .min_size(egui::vec2(84.0, 36.0)),
                        ),
                        &save_label,
                    )
                    .clicked()
                    {
                        save = true;
                    }
                    if chip_button(ui, cancel_label, false).clicked() {
                        cancel = true;
                    }
                });
            });
        if save && !core::is_effectively_blank(&dialog.draft) {
            self.rename_playlist(&dialog.playlist_id, &dialog.draft);
        } else if open && !cancel {
            self.rename_dialog = Some(dialog);
        }
    }

    fn add_dialog_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.add_dialog.take() else {
            return;
        };
        let mut open = true;
        let mut chosen: Option<String> = None;
        let mut create_new = false;
        let target_name = dialog.target_playlist.as_ref().and_then(|id| {
            self.playlists
                .iter()
                .find(|p| &p.id == id)
                .map(|p| p.name.clone())
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        let tracks = &self.tracks;
        // The picker lists the whole library: a search/favorites filter
        // active behind the dialog must not hide tracks from it.
        // Rows index `tracks` directly -- materialising a 0..len
        // Vec<usize> allocated 80 KB per frame at 10k tracks.
        // Both lists scroll within a height that leaves the dialog
        // header/footer reachable on short windows / high zoom;
        // an unscrollable playlist column clipped Create & add
        // once the user had more than a handful of playlists.
        let screen_height = ctx.screen_rect().height();
        let track_list_max = dialog_list_max_height(screen_height, 190.0, 320.0);
        let playlist_list_max = dialog_list_max_height(screen_height, 190.0, 260.0);
        egui::Window::new(self.tr(self.t().add_to_playlist_title))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .default_pos(dialog_pos(ctx, egui::vec2(360.0, 380.0)))
            .max_width((ctx.screen_rect().width() - 24.0).max(260.0))
            .max_height((ctx.screen_rect().height() - 24.0).max(280.0))
            .show(ctx, |ui| {
                if let Some(name) = &target_name {
                    // Pick tracks for a specific playlist (original add dialog).
                    let heading = self.pick_lazy(
                        || format!("Add music to {name}"),
                        || format!("افزودن موسیقی به {name}"),
                    );
                    sr_label(
                        ui.label(
                            egui::RichText::new(heading.as_str())
                                .size(13.0)
                                .strong()
                                .color(TEXT),
                        ),
                        &heading,
                    );
                    sr_label(
                        ui.label(
                            egui::RichText::new(self.tr(self.t().select_songs))
                                .size(11.0)
                                .color(MUTED),
                        ),
                        self.t().select_songs,
                    );
                    ui.add_space(6.0);
                    if tracks.is_empty() {
                        sr_label(
                            ui.label(
                                egui::RichText::new(self.tr(self.t().library_empty_add))
                                    .size(11.5)
                                    .color(MUTED),
                            ),
                            self.t().library_empty_add,
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("add-track-list")
                            .max_height(track_list_max)
                            .show_rows(ui, 36.0, tracks.len(), |ui, range| {
                                for row in range {
                                    let track = &tracks[row];
                                    let mut checked = dialog.picked.contains(&track.path);
                                    let label = format!(
                                        "{} — {}",
                                        display_text(&track.title),
                                        display_text(&track.artist)
                                    );
                                    let checkbox = ui.checkbox(&mut checked, truncate(&label, 44));
                                    let checkbox = sr_toggle(
                                        checkbox,
                                        &format!("{} — {}", track.title, track.artist),
                                        checked,
                                    );
                                    if checkbox.changed() {
                                        if checked {
                                            dialog.picked.insert(track.path.clone());
                                        } else {
                                            dialog.picked.remove(&track.path);
                                        }
                                    }
                                }
                            });
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        let selected_label =
                            format!("{} {}", dialog.picked.len(), self.tr(self.t().selected));
                        sr_label(
                            ui.label(
                                egui::RichText::new(selected_label.as_str())
                                    .size(11.0)
                                    .color(MUTED),
                            ),
                            &selected_label,
                        );
                        ui.with_layout(self.trailing_layout(), |ui| {
                            if sr_button(
                                ui.add_enabled(
                                    !dialog.picked.is_empty(),
                                    egui::Button::new(
                                        egui::RichText::new(self.tr(self.t().add_selected_btn))
                                            .color(ON_ACCENT)
                                            .strong(),
                                    )
                                    .fill(ACCENT)
                                    .rounding(egui::Rounding::same(10.0)),
                                ),
                                self.t().add_selected_btn,
                            )
                            .clicked()
                            {
                                chosen = dialog.target_playlist.clone();
                            }
                        });
                    });
                    return;
                }
                let heading = self.pick_lazy(
                    || {
                        format!(
                            "Add {} track{} to:",
                            dialog.track_paths.len(),
                            if dialog.track_paths.len() == 1 {
                                ""
                            } else {
                                "s"
                            }
                        )
                    },
                    || format!("افزودن {} آهنگ به:", dialog.track_paths.len()),
                );
                sr_label(
                    ui.label(egui::RichText::new(heading.as_str()).size(12.5).color(TEXT)),
                    &heading,
                );
                ui.add_space(6.0);
                if self.playlists.is_empty() {
                    sr_label(
                        ui.label(
                            egui::RichText::new(self.tr(self.t().no_playlists_yet))
                                .size(11.0)
                                .color(MUTED),
                        ),
                        self.t().no_playlists_yet,
                    );
                }
                egui::ScrollArea::vertical()
                    .id_salt("add-playlist-list")
                    .max_height(playlist_list_max)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for playlist in &self.playlists {
                            let (id, name, count) =
                                (&playlist.id, &playlist.name, playlist.tracks.len());
                            if sr_button(
                                ui.add_sized(
                                    [ui.available_width(), 36.0],
                                    egui::Button::new(format!(
                                        "{}  ({count})",
                                        display_truncated(name, 36)
                                    ))
                                    .wrap_mode(egui::TextWrapMode::Truncate)
                                    .fill(SURFACE_RAISED)
                                    .rounding(egui::Rounding::same(10.0)),
                                ),
                                name,
                            )
                            .clicked()
                            {
                                chosen = Some(id.clone());
                            }
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    let name_response = ui.add(
                        egui::TextEdit::singleline(&mut dialog.new_name)
                            .id(text_field_id("add-playlist"))
                            .hint_text(self.tr(self.t().new_playlist_name))
                            .desired_width((ui.available_width() - 118.0).max(110.0)),
                    );
                    let name_response =
                        sr_text_edit(name_response, self.t().new_playlist_name, &dialog.new_name);
                    if name_response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        create_new = true;
                    }
                    if sr_button(
                        ui.add(
                            egui::Button::new(
                                egui::RichText::new(self.tr(self.t().create_and_add))
                                    .color(ON_ACCENT)
                                    .strong(),
                            )
                            .fill(ACCENT)
                            .rounding(egui::Rounding::same(10.0))
                            .min_size(egui::vec2(0.0, 36.0)),
                        ),
                        self.t().create_and_add,
                    )
                    .clicked()
                    {
                        create_new = true;
                    }
                });
            });
        // Materialise the picked set only on the frame it is
        // actually added, not on every frame the dialog is open.
        if (chosen.is_some() || create_new)
            && dialog.target_playlist.is_some()
            && !dialog.picked.is_empty()
        {
            // Picker (library) order, not HashSet iteration order.
            let order: Vec<SharedPath> = self.tracks.iter().map(|t| t.path.clone()).collect();
            dialog.track_paths = core::ordered_selection(&order, &dialog.picked);
        }
        if let Some(id) = chosen {
            self.add_paths_to_playlist(&id, &dialog.track_paths);
            self.selected.clear();
        } else if create_new {
            // Empty name: create_playlist's own "Playlist N" default,
            // not a playlist literally named "Favorites".
            let id = self.create_playlist(&dialog.new_name);
            self.add_paths_to_playlist(&id, &dialog.track_paths);
            self.selected.clear();
        } else if open {
            self.add_dialog = Some(dialog);
        }
    }
}

impl eframe::App for SamavaApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Deferred startup restore: let the first frame draw (window
        // visible, UI responsive), then enqueue the restore on the
        // async import worker from the second update onwards.
        if self.pending_startup.is_some() {
            if self.startup_frames_drawn == 0 {
                self.startup_frames_drawn = 1;
                ctx.request_repaint();
            } else {
                self.begin_startup_restore();
            }
        }
        self.tick(ctx);
        self.top_bar(ctx);
        self.footer(ctx);
        let width = ctx.screen_rect().width();
        let right_width = side_column_width(width);
        let right_frame = egui::Frame::default()
            .fill(BG)
            .inner_margin(egui::Margin::symmetric(8.0, 4.0));
        (if self.lang == i18n::Lang::Fa {
            egui::SidePanel::left("side-column")
        } else {
            egui::SidePanel::right("side-column")
        })
        .exact_width(right_width)
        .resizable(false)
        .frame(right_frame)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("right-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Pin the scroll content to the column width: a
                    // too-wide child (long unwrapped label, fixed-size
                    // button row) must wrap/shrink inside the column,
                    // never widen the layout so the right edge (12k EQ
                    // band, slider ends) clips off-screen.
                    ui.set_width(ui.available_width());
                    self.now_playing_panel(ui);
                    ui.add_space(12.0);
                    let studio = ui.scope(|ui| self.effects_panel(ui)).response;
                    if self.scroll_to_studio {
                        self.scroll_to_studio = false;
                        studio.scroll_to_me(Some(egui::Align::TOP));
                    }
                    // Sound Studio sits directly under Now Playing
                    // (above); playlists stay reachable via the
                    // always-visible chips in the library and the
                    // panel below.
                    self.playlists_panel(ui);
                    ui.add_space(10.0);
                });
        });
        let central_frame = egui::Frame::default()
            .fill(BG)
            .inner_margin(egui::Margin::symmetric(12.0, 4.0));
        egui::CentralPanel::default()
            .frame(central_frame)
            .show(ctx, |ui| {
                if self.open_playlist.is_some() {
                    self.playlist_view_panel(ui);
                } else if self.filter_mode == FilterMode::Playlists {
                    self.playlists_overview_panel(ui);
                } else {
                    self.library_panel(ui);
                }
            });
        self.add_dialog_window(ctx);
        self.rename_dialog_window(ctx);
        self.queue_window(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.media_session.shutdown();
        self.save_settings_now();
        self.flush_track_cache();
    }
}

// --- Small drawing / widget helpers (no icon-font dependency) ---

/// Horizontal row that mirrors in Persian. `ui.with_layout` alone
/// would claim the panel's full height; this allocates like
/// `ui.horizontal` (full width, content height) with a chosen direction.
fn header_row<R>(rtl: bool, ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    let layout = if rtl {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    ui.allocate_ui_with_layout(size, layout, add_contents).inner
}

/// Wrapping action row that mirrors in Persian (Play first at the
/// reading-start edge). `ui.horizontal_wrapped` always starts at
/// the left, so Persian action rows read back-to-front.
fn wrapped_row<R>(
    rtl: bool,
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let size = egui::vec2(ui.available_width(), 36.0);
    let layout = if rtl {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    }
    .with_main_wrap(true);
    ui.allocate_ui_with_layout(size, layout, add_contents).inner
}

/// First-show position for a dialog/queue window of `size`, centred
/// on the app window (egui's default is the top-left corner, where
/// dialogs covered the library header). Clamped on-screen for the
/// minimum window / high UI zoom; the user can still drag it.
fn dialog_pos(ctx: &egui::Context, size: egui::Vec2) -> egui::Pos2 {
    let screen = ctx.screen_rect();
    let pos = screen.center() - size / 2.0;
    egui::pos2(
        pos.x.clamp(
            screen.left() + 8.0,
            (screen.right() - size.x - 8.0).max(screen.left() + 8.0),
        ),
        pos.y.clamp(
            screen.top() + 8.0,
            (screen.bottom() - size.y - 8.0).max(screen.top() + 8.0),
        ),
    )
}

/// Width a fixed-size widget may actually take: its desired width,
/// shrunk to the space on offer. Fixed widths wider than their
/// column (strength buttons in a narrow side column, the EQ sliders)
/// otherwise expand the parent frame past the window edge.
fn fit_width(desired: f32, available: f32) -> f32 {
    desired.min(available.max(0.0)).max(0.0)
}

/// Scrollable list height inside the add-to-playlist dialog: the
/// preferred cap, shrunk on short windows / high UI zoom so the
/// dialog's header and footer rows stay reachable instead of
/// clipping below the window edge. `chrome` is the dialog height
/// outside the list (title bar, labels, separator, footer row).
fn dialog_list_max_height(screen_height: f32, chrome: f32, cap: f32) -> f32 {
    (screen_height - chrome).clamp(80.0, cap)
}

/// Preferred minimum window size in OS-logical pixels at 100% zoom
/// (the builder value in `main`); see `min_inner_size_points`.
const MIN_WINDOW_LOGICAL: egui::Vec2 = egui::vec2(980.0, 640.0);

/// Minimum window size to enforce, in egui points, for a monitor of
/// `monitor_points` (egui points, as egui reports it) at UI `zoom`.
///
/// The physical minimum is `MIN_WINDOW_LOGICAL` scaled by
/// `min(zoom, 1)`: zooming in must not force the window to grow
/// (the layout narrows instead), and zooming out may shrink the
/// window while keeping the same layout width in points. It is
/// then capped to the monitor's logical size so the minimum never
/// exceeds the screen on small or high-DPI displays. Without
/// monitor info (some Wayland compositors) the uncapped value is
/// used, which still fixes the saved-high-zoom case.
fn min_inner_size_points(monitor_points: Option<egui::Vec2>, zoom: f32) -> egui::Vec2 {
    let zoom = if zoom.is_finite() {
        zoom.clamp(storage::UI_ZOOM_MIN, storage::UI_ZOOM_MAX)
    } else {
        1.0
    };
    let mut logical = MIN_WINDOW_LOGICAL * zoom.min(1.0);
    if let Some(monitor) = monitor_points {
        // Monitor size in points -> OS-logical pixels.
        let monitor_logical = monitor * zoom;
        if monitor_logical.x.is_finite() && monitor_logical.x > 0.0 {
            logical.x = logical.x.min(monitor_logical.x);
        }
        if monitor_logical.y.is_finite() && monitor_logical.y > 0.0 {
            logical.y = logical.y.min(monitor_logical.y);
        }
    }
    logical / zoom
}

/// Side column (Now Playing / Sound Studio / Playlists) width for a
/// window width: grows with the window between a floor that still
/// fits the 5-band EQ rack and a cap that leaves the library room.
/// At the default 1320 and at 1500 it is the full 388.
fn side_column_width(window_width: f32) -> f32 {
    if window_width < 980.0 {
        // High UI zoom (Ctrl/Cmd +) shrinks the effective width in
        // points: at 200% on the default window this is ~660. The
        // 332 floor would leave the library ~300 and clip its rows,
        // so the column narrows with the window instead (the EQ rack
        // and transport fit in 272; see fit_width / play_width).
        (window_width * 0.42).clamp(272.0, 332.0)
    } else {
        (window_width * 0.30).clamp(332.0, 388.0)
    }
}

/// Top bar drops the brand subtitle below this width (narrow
/// window / high UI zoom) so Add music / Add folder / EN-FA /
/// GitHub never clip.
fn top_bar_compact(window_width: f32) -> bool {
    window_width < 760.0
}

/// Footer status message yields below this width so the owner
/// attribution and chips stay fully visible.
fn footer_show_message(window_width: f32) -> bool {
    window_width >= 560.0
}

/// Now Playing art edge: half the side column, but capped smaller
/// on short windows so Sound Studio starts closer to the fold.
fn now_playing_art_edge(available_width: f32, screen_height: f32) -> f32 {
    let cap = if screen_height < 720.0 { 124.0 } else { 168.0 };
    (available_width * 0.52).clamp(104.0, cap)
}

fn panel_frame() -> egui::Frame {
    egui::Frame::default()
        .fill(SURFACE)
        .rounding(egui::Rounding::same(20.0))
        .stroke(egui::Stroke::new(1.0_f32, LINE))
        .inner_margin(egui::Margin::same(16.0))
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(0.0, 6.0),
            blur: 18.0,
            spread: 0.0,
            color: egui::Color32::from_black_alpha(70),
        })
}

/// Sound Studio gets a stronger frame than the other cards: accent edge
/// and a slightly lifted fill, so it reads as the featured panel.
fn studio_frame() -> egui::Frame {
    egui::Frame::default()
        .fill(egui::Color32::from_rgb(0x1d, 0x1a, 0x2b))
        .rounding(egui::Rounding::same(20.0))
        .stroke(egui::Stroke::new(1.25_f32, ACCENT_STRONG))
        .inner_margin(egui::Margin::same(16.0))
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(0.0, 8.0),
            blur: 22.0,
            spread: 0.0,
            color: egui::Color32::from_black_alpha(90),
        })
}

/// Inset card inside a panel (Auto EQ controls, EQ rack).
fn inset_frame(active: bool) -> egui::Frame {
    egui::Frame::default()
        .fill(if active { MINT_TINT } else { SURFACE_RAISED })
        .rounding(egui::Rounding::same(14.0))
        .stroke(egui::Stroke::new(
            1.0_f32,
            if active {
                egui::Color32::from_rgba_unmultiplied(0x78, 0xdb, 0xc6, 90)
            } else {
                LINE
            },
        ))
        .inner_margin(egui::Margin::same(12.0))
}

/// Screen-reader text for a string that was shaped for display.
///
/// Persian UI text is reshaped into Arabic presentation forms in
/// visual (left-to-right) order so egui can draw it (see i18n::shape).
/// Handing that to AccessKit would make NVDA/VoiceOver/Orca read
/// disconnected letter forms back-to-front. This undoes both steps:
/// NFKC maps presentation forms back to base letters, then bidi runs
/// are put back in logical order (Arabic runs reversed, embedded
/// Latin/digit runs kept as-is). Latin-only text passes through
/// unchanged. Verified by a round-trip test over every FA string.
fn sr_text(display: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    // Only display-shaped text needs undoing: it always contains
    // Arabic presentation forms. Already-logical Persian (base
    // letters) and Latin text pass through untouched, so callers may
    // hand in either form.
    if !display
        .chars()
        .any(|c| ('\u{fb50}'..='\u{feff}').contains(&c))
    {
        return display.to_string();
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Run {
        Arabic,
        Ltr,
        Neutral,
    }
    fn classify(c: char) -> Run {
        match c {
            // Arabic-Indic digits are written left-to-right inside RTL text.
            '\u{0660}'..='\u{0669}' | '\u{06f0}'..='\u{06f9}' => Run::Ltr,
            '\u{0600}'..='\u{06ff}'
            | '\u{0750}'..='\u{077f}'
            | '\u{0870}'..='\u{08ff}' // Arabic Extended-B/A
            | '\u{fb50}'..='\u{feff}'
            | '\u{200c}'
            | '\u{200d}' => Run::Arabic,
            c if c.is_alphanumeric() => Run::Ltr,
            _ => Run::Neutral,
        }
    }
    // Normalize per display glyph, keeping each glyph's expansion as
    // one unit: a lam-alef ligature (لا) is a single presentation
    // form that NFKC expands to two base letters in logical order.
    // Reversing the whole normalized string would also reverse that
    // pair (آفلاین -> آفالین); reversing glyph units does not.
    let mut units: Vec<(Run, String)> = display
        .chars()
        .map(|c| {
            // Only presentation forms need NFKC; normalizing the
            // rest would rewrite e.g. "…" to "..." for no benefit.
            let unit: String = if ('\u{fb50}'..='\u{feff}').contains(&c) {
                c.nfkc().collect()
            } else {
                c.to_string()
            };
            let kind = unit.chars().next().map(classify).unwrap_or(Run::Neutral);
            (kind, unit)
        })
        .collect();
    // Neutrals between two Latin/digit runs belong to that run:
    // otherwise reversing run order would also reverse the words of
    // a Latin phrase inside Persian text ("Space / K" -> "K / Space",
    // "Switch language" -> "language Switch"). A '.' or bidi mark
    // touching a Latin run attaches to it too (".m3u8" filenames);
    // brackets and other punctuation stay neutral, which is what
    // puts "(Q)" back the right way round.
    let mut i = 0;
    while i < units.len() {
        if units[i].0 != Run::Neutral {
            i += 1;
            continue;
        }
        let start = i;
        while i < units.len() && units[i].0 == Run::Neutral {
            i += 1;
        }
        let prev = (start > 0).then(|| units[start - 1].0);
        let next = units.get(i).map(|u| u.0);
        if prev == Some(Run::Ltr) && next == Some(Run::Ltr) {
            for unit in &mut units[start..i] {
                unit.0 = Run::Ltr;
            }
        } else {
            // Attach '.'/marks from the Latin side inward.
            let attachable =
                |u: &(Run, String)| matches!(u.1.as_str(), "." | "\u{200e}" | "\u{200f}");
            if next == Some(Run::Ltr) {
                let mut j = i;
                while j > start && attachable(&units[j - 1]) {
                    units[j - 1].0 = Run::Ltr;
                    j -= 1;
                }
            }
            if prev == Some(Run::Ltr) {
                let mut j = start;
                while j < i && attachable(&units[j]) {
                    units[j].0 = Run::Ltr;
                    j += 1;
                }
            }
        }
    }
    let mut runs: Vec<(Run, Vec<String>)> = Vec::new();
    for (kind, unit) in units {
        match runs.last_mut() {
            Some((last_kind, texts)) if *last_kind == kind => texts.push(unit),
            _ => runs.push((kind, vec![unit])),
        }
    }
    let mut out = String::with_capacity(display.len());
    for (kind, texts) in runs.iter().rev() {
        match kind {
            // Arabic and neutral runs were mirrored for display;
            // Latin/digit runs were not.
            Run::Arabic | Run::Neutral => {
                for unit in texts.iter().rev() {
                    out.push_str(unit);
                }
            }
            Run::Ltr => {
                for unit in texts {
                    out.push_str(unit);
                }
            }
        }
    }
    out
}

/// Give a widget a screen-reader name in logical order. `label` may
/// be a display-shaped string; it is unshaped by [`sr_text`]. Call
/// after the widget is added: this overrides the name egui derived
/// from the (shaped, possibly truncated or glyph-only) button text.
fn sr_button(response: egui::Response, label: &str) -> egui::Response {
    let enabled = response.enabled;
    // Lazy: egui only calls this closure on an event / when
    // AccessKit is active, so unshaping (an allocation, and real
    // work for Persian) must not happen eagerly every frame.
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, sr_text(label))
    });
    scroll_focus_into_view(&response);
    response
}

/// Tabbing through a scroll area (side column, playlist chips, long
/// lists) used to move focus to widgets outside the viewport, so
/// keyboard focus was invisible until the user scrolled by hand.
/// On focus gain, scroll just enough to reveal the widget.
fn scroll_focus_into_view(response: &egui::Response) {
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
}

/// Like [`sr_button`], for a toggle/selectable control: also reports
/// the on/off state, which is otherwise colour-only.
fn sr_toggle(response: egui::Response, label: &str, on: bool) -> egui::Response {
    let enabled = response.enabled;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, sr_text(label))
    });
    scroll_focus_into_view(&response);
    response
}

/// Like [`sr_button`], for a slider: reports name + numeric value so
/// assistive tech can announce and adjust it.
fn sr_slider(response: egui::Response, label: &str, value: f64) -> egui::Response {
    let enabled = response.enabled;
    response.widget_info(|| egui::WidgetInfo::slider(enabled, value, sr_text(label)));
    scroll_focus_into_view(&response);
    response
}

/// Screen-reader name for a plain label (headings, hints).
fn sr_label(response: egui::Response, label: &str) -> egui::Response {
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, sr_text(label)));
    response
}

/// Screen-reader name for a text field, whose hint alone is not a
/// label once text is entered.
fn sr_text_edit(response: egui::Response, label: &str, value: &str) -> egui::Response {
    let enabled = response.enabled;
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::text_edit(enabled, value, value);
        info.label = Some(sr_text(label));
        info
    });
    scroll_focus_into_view(&response);
    response
}

/// Visible keyboard-focus ring for the custom-drawn controls. egui
/// buttons paint their own focus state; allocate_exact_size widgets
/// paint nothing, so Tab focus used to be invisible on the switch,
/// transport icons, hearts, rows and sliders.
fn focus_ring(ui: &egui::Ui, response: &egui::Response, rounding: f32) {
    scroll_focus_into_view(response);
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.0),
            egui::Rounding::same(rounding + 2.0),
            egui::Stroke::new(2.0_f32, ACCENT),
        );
    }
}

/// Home/End target for a focused custom slider (the egui built-in
/// seek/volume sliders already do this; the custom EQ/FX sliders
/// did not). End wins if both somehow arrive in one frame.
fn slider_edge_value(home: bool, end: bool, range: &std::ops::RangeInclusive<f64>) -> Option<f64> {
    if end {
        Some(*range.end())
    } else if home {
        Some(*range.start())
    } else {
        None
    }
}

/// Keyboard + screen-reader adjustment for the custom sliders, which
/// egui's built-in Slider would have handled: arrow keys in the
/// slider's orientation (locked so they adjust instead of moving
/// focus), PageUp/PageDown for coarse steps, Home/End for the
/// range ends, and AccessKit
/// Increment/Decrement/SetValue actions from assistive tech.
/// Returns (steps, set_value): apply steps * step, or the absolute
/// value when the screen reader set one.
fn slider_keyboard(
    ui: &egui::Ui,
    response: &egui::Response,
    vertical: bool,
    range: std::ops::RangeInclusive<f64>,
) -> (i32, Option<f64>) {
    // Read focus BEFORE `ui.input`: egui's Context is a single
    // RwLock and `input()` holds the write lock, so calling
    // `response.has_focus()` (which re-enters `ctx.input`) inside
    // the closure self-deadlocks the UI thread on the first frame.
    let focused = response.has_focus();
    if focused {
        ui.ctx().memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: !vertical,
                    vertical_arrows: vertical,
                    ..Default::default()
                },
            );
        });
    }
    let (dec_key, inc_key) = if vertical {
        (egui::Key::ArrowDown, egui::Key::ArrowUp)
    } else {
        (egui::Key::ArrowLeft, egui::Key::ArrowRight)
    };
    let mut steps: i32 = 0;
    let mut set_value: Option<f64> = None;
    ui.input(|input| {
        if focused {
            steps += input.num_presses(inc_key) as i32;
            steps -= input.num_presses(dec_key) as i32;
            steps += 10 * input.num_presses(egui::Key::PageUp) as i32;
            steps -= 10 * input.num_presses(egui::Key::PageDown) as i32;
            if let Some(edge) = slider_edge_value(
                input.num_presses(egui::Key::Home) > 0,
                input.num_presses(egui::Key::End) > 0,
                &range,
            ) {
                set_value = Some(edge);
            }
        }
        steps += input
            .num_accesskit_action_requests(response.id, egui::accesskit::Action::Increment)
            as i32;
        steps -= input
            .num_accesskit_action_requests(response.id, egui::accesskit::Action::Decrement)
            as i32;
        for request in
            input.accesskit_action_requests(response.id, egui::accesskit::Action::SetValue)
        {
            if let Some(egui::accesskit::ActionData::NumericValue(value)) = request.data {
                set_value = Some(value);
            }
        }
    });
    (steps, set_value)
}

/// Uniform pill/chip button used for playlist actions, filters and
/// strength choices so every secondary action looks the same.
fn chip_button(ui: &mut egui::Ui, label: impl AsRef<str>, on: bool) -> egui::Response {
    let button = egui::Button::new(egui::RichText::new(label.as_ref()).size(11.5).color(if on {
        ACCENT
    } else {
        TEXT
    }))
    .fill(if on { ACCENT_TINT } else { SURFACE_RAISED })
    .stroke(egui::Stroke::new(
        1.0_f32,
        if on { ACCENT_STRONG } else { LINE },
    ))
    .rounding(egui::Rounding::same(10.0))
    .min_size(egui::vec2(0.0, 36.0));
    // An "on" chip (active filter) must report its selected state,
    // not just its accent fill.
    if on {
        sr_toggle(ui.add(button), label.as_ref(), true)
    } else {
        sr_button(ui.add(button), label.as_ref())
    }
}

/// Pill toggle switch (Auto EQ). Returns true when clicked. The
/// screen-reader name stays the short `label`; `tooltip` explains.
fn toggle_switch(
    ui: &mut egui::Ui,
    on: bool,
    rtl: bool,
    label: impl AsRef<str>,
    tooltip: impl AsRef<str>,
) -> bool {
    // Hit area is taller than the 27pt pill so it is an easy pointer/
    // touch target; the pill itself is centred inside it.
    let (hit, response) = ui.allocate_exact_size(egui::vec2(52.0, 40.0), egui::Sense::click());
    let rect = egui::Rect::from_center_size(hit.center(), egui::vec2(48.0, 27.0));
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        egui::Rounding::same(14.0),
        if on {
            MINT
        } else {
            egui::Color32::from_rgb(0x33, 0x31, 0x45)
        },
    );
    // Knob travels toward the reading-end when on (left in Persian),
    // matching the mirrored panel around it.
    let knob_x = if on != rtl {
        rect.right() - 14.0
    } else {
        rect.left() + 14.0
    };
    painter.circle_filled(
        egui::pos2(knob_x, rect.center().y),
        10.0,
        if on {
            egui::Color32::from_rgb(0x0e, 0x2a, 0x24)
        } else {
            MUTED
        },
    );
    focus_ring(ui, &response, 14.0);
    sr_toggle(response, label.as_ref(), on)
        .on_hover_text(tooltip.as_ref())
        .clicked()
}

/// Three fader lines with knobs — the Sound Studio mark.
fn draw_sliders_icon(painter: &egui::Painter, center: egui::Pos2, size: f32, color: egui::Color32) {
    let offsets = [-0.62_f32, 0.0, 0.62];
    let knob_at = [-0.35_f32, 0.42, -0.05];
    for (i, off) in offsets.iter().enumerate() {
        let x = center.x + off * size;
        painter.line_segment(
            [
                egui::pos2(x, center.y - size * 0.85),
                egui::pos2(x, center.y + size * 0.85),
            ],
            egui::Stroke::new((size * 0.14).max(1.6), color),
        );
        painter.circle_filled(
            egui::pos2(x, center.y + knob_at[i] * size),
            size * 0.30,
            color,
        );
        painter.circle_filled(
            egui::pos2(x, center.y + knob_at[i] * size),
            size * 0.13,
            SURFACE_RAISED,
        );
    }
}

/// Stack of text lines in a box measured to the widest line, aligned
/// to the reading-start edge. A plain nested vertical would claim the
/// full row width and overlap trailing items in right-to-left rows.
fn text_block(rtl: bool, ui: &mut egui::Ui, lines: &[(String, f32, egui::Color32, bool)]) {
    text_block_reserved(rtl, ui, lines, 0.0);
}

/// `text_block` that also leaves `reserve` points for a trailing
/// item (Reset chip, Auto EQ switch, spectrum pill) so the text
/// wraps inside the row instead of pushing the trailing item — and
/// the whole side column — past the window edge on narrow widths
/// or with long Persian strings.
fn text_block_reserved(
    rtl: bool,
    ui: &mut egui::Ui,
    lines: &[(String, f32, egui::Color32, bool)],
    reserve: f32,
) {
    let measured: Vec<f32> = lines
        .iter()
        .map(|(text, size, color, _)| {
            ui.painter()
                .layout_no_wrap(text.clone(), egui::FontId::proportional(*size), *color)
                .size()
                .x
        })
        .collect();
    let width = fit_width(
        measured.iter().copied().fold(0.0_f32, f32::max) + 2.0,
        ui.available_width() - reserve,
    )
    .max(40.0);
    let height: f32 = lines
        .iter()
        .zip(&measured)
        .map(|((_, size, _, _), line_width)| {
            let rows = (line_width / width).ceil().max(1.0);
            rows * size * 1.45
        })
        .sum::<f32>()
        + 4.0;
    let align = if rtl {
        egui::Align::RIGHT
    } else {
        egui::Align::LEFT
    };
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::top_down(align),
        |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (text, size, color, strong) in lines {
                let mut rich = egui::RichText::new(text).size(*size).color(*color);
                if *strong {
                    rich = rich.strong();
                }
                sr_label(ui.add(egui::Label::new(rich).wrap()), text);
            }
        },
    );
}

/// Shape standalone user text (track/playlist names) for display:
/// Persian/Arabic names must join and reorder even in English mode,
/// otherwise egui draws them as disconnected letters in logical order.
/// Latin text passes through unchanged.
fn display_text(text: &str) -> std::borrow::Cow<'_, str> {
    i18n::shape_cow(text)
}

/// Truncate logical text first, then shape for display. The old
/// order (shape, then truncate the visual string) cut the
/// *beginning* of long Persian names and left the ellipsis at the
/// reading-start edge. Latin text that fits stays borrowed.
fn display_truncated<'a>(text: &'a str, max_chars: usize) -> std::borrow::Cow<'a, str> {
    match truncate(text, max_chars) {
        std::borrow::Cow::Borrowed(fits) => display_text(fits),
        std::borrow::Cow::Owned(cut) => std::borrow::Cow::Owned(i18n::shape_cow(&cut).into_owned()),
    }
}

/// Truncate to `max_chars` chars with an ellipsis. Borrows when the
/// text already fits (the common row case: no allocation before
/// egui's own copy), and never scans past `max_chars + 1` chars, so
/// a hostile megabyte-long tag costs the same as a short title.
fn truncate(text: &str, max_chars: usize) -> std::borrow::Cow<'_, str> {
    // Start of the (max_chars + 1)-th char, if the text is longer.
    let Some((_, _)) = text.char_indices().nth(max_chars) else {
        return std::borrow::Cow::Borrowed(text);
    };
    // Keep max_chars - 1 chars (none when max_chars == 0) + ellipsis:
    // the start of the max_chars-th char is exactly that cut point.
    let keep = if max_chars == 0 {
        0
    } else {
        text.char_indices()
            .nth(max_chars - 1)
            .map(|(i, _)| i)
            .unwrap_or(text.len())
    };
    let mut out = String::with_capacity(keep + '…'.len_utf8());
    out.push_str(&text[..keep]);
    out.push('…');
    std::borrow::Cow::Owned(out)
}

/// Centre-crop UVs so non-square art fills a square without stretching.
fn cover_uv(size: [u32; 2]) -> egui::Rect {
    let (w, h) = (size[0] as f32, size[1] as f32);
    if w > h && h > 0.0 {
        let inset = (1.0 - h / w) / 2.0;
        egui::Rect::from_min_max(egui::pos2(inset, 0.0), egui::pos2(1.0 - inset, 1.0))
    } else if h > w && w > 0.0 {
        let inset = (1.0 - w / h) / 2.0;
        egui::Rect::from_min_max(egui::pos2(0.0, inset), egui::pos2(1.0, 1.0 - inset))
    } else {
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
    }
}

/// Shapes for cached cover art in a rounded square: the textured
/// fill and its hairline border as *separate* shapes.
///
/// They must not be one `RectShape`: epaint tessellates a textured
/// rect's fill into a mesh whose `texture_id` is the cover, then
/// tessellates the same shape's stroke into that mesh with
/// `Mesh::colored_vertex`, which debug-asserts the mesh still uses
/// the default (font) texture — so a stroked textured rect panics
/// every debug build that shows cover art (epaint mesh.rs), and in
/// release the border vertices sample the cover texture at the
/// white-pixel UV instead of the border colour. egui's own image
/// widget likewise paints textured rects with `Stroke::NONE`.
/// The border shape is untextured (transparent fill, zero UV), so
/// it lands in the default-texture mesh as intended.
fn cover_shapes(
    rect: egui::Rect,
    rounding: f32,
    texture_id: egui::TextureId,
    size: [u32; 2],
) -> [egui::Shape; 2] {
    [
        egui::Shape::Rect(egui::epaint::RectShape {
            rect,
            rounding: egui::Rounding::same(rounding),
            fill: egui::Color32::WHITE,
            stroke: egui::Stroke::NONE,
            blur_width: 0.0,
            fill_texture_id: texture_id,
            uv: cover_uv(size),
        }),
        egui::Shape::Rect(egui::epaint::RectShape {
            rect,
            rounding: egui::Rounding::same(rounding),
            fill: egui::Color32::TRANSPARENT,
            stroke: egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 36),
            ),
            blur_width: 0.0,
            fill_texture_id: Default::default(),
            uv: egui::Rect::ZERO,
        }),
    ]
}

/// Paint cached cover art into a rounded square (now-playing + rows).
fn paint_cover(painter: &egui::Painter, rect: egui::Rect, rounding: f32, cover: &CachedCover) {
    for shape in cover_shapes(rect, rounding, cover.texture.id(), cover.size) {
        painter.add(shape);
    }
}

fn draw_music_note(painter: &egui::Painter, center: egui::Pos2, size: f32, color: egui::Color32) {
    // Note head (tilted ellipse approximated by a circle), stem and flag.
    let head = egui::pos2(center.x - size * 0.38, center.y + size * 0.52);
    painter.circle_filled(head, size * 0.42, color);
    let stem_top = egui::pos2(center.x + size * 0.04, center.y - size * 0.95);
    let stem_bottom = egui::pos2(center.x + size * 0.04, center.y + size * 0.52);
    painter.line_segment(
        [stem_bottom, stem_top],
        egui::Stroke::new((size * 0.16).max(1.5), color),
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            stem_top,
            egui::pos2(center.x + size * 0.78, center.y - size * 0.62),
            egui::pos2(center.x + size * 0.78, center.y - size * 0.08),
            egui::pos2(center.x + size * 0.04, center.y - size * 0.42),
        ],
        color,
        egui::Stroke::NONE,
    ));
}

#[derive(Clone, Copy)]
enum Icon {
    Prev,
    Next,
    Up,
    Down,
}

fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    enabled: bool,
    tooltip: impl AsRef<str>,
) -> egui::Response {
    icon_button_sized(ui, icon, enabled, tooltip, 40.0)
}

fn icon_button_sized(
    ui: &mut egui::Ui,
    icon: Icon,
    enabled: bool,
    tooltip: impl AsRef<str>,
    size: f32,
) -> egui::Response {
    // Disabled (Prev/Next with nothing playing, reorder at the list
    // edge): hover-only sense, so it leaves the Tab order and cannot
    // be "activated" into a no-op; the tooltip still explains it.
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), sense);
    let color = if !enabled {
        QUIET
    } else if response.hovered() {
        ACCENT
    } else {
        TEXT
    };
    if response.hovered() && enabled {
        ui.painter().rect_filled(
            rect,
            egui::Rounding::same(10.0),
            egui::Color32::from_rgba_unmultiplied(0xb4, 0x9b, 0xff, 24),
        );
    }
    let c = rect.center();
    let painter = ui.painter();
    // Glyph coordinates are designed for the 36 pt transport size.
    let s = size / 36.0;
    match icon {
        Icon::Prev => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(c.x + 7.0 * s, c.y - 8.0 * s),
                    egui::pos2(c.x + 7.0 * s, c.y + 8.0 * s),
                    egui::pos2(c.x - 5.0 * s, c.y),
                ],
                color,
                egui::Stroke::NONE,
            ));
            painter.line_segment(
                [
                    egui::pos2(c.x - 8.0 * s, c.y - 8.0 * s),
                    egui::pos2(c.x - 8.0 * s, c.y + 8.0 * s),
                ],
                egui::Stroke::new(2.5 * s, color),
            );
        }
        Icon::Next => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(c.x - 7.0 * s, c.y - 8.0 * s),
                    egui::pos2(c.x - 7.0 * s, c.y + 8.0 * s),
                    egui::pos2(c.x + 5.0 * s, c.y),
                ],
                color,
                egui::Stroke::NONE,
            ));
            painter.line_segment(
                [
                    egui::pos2(c.x + 8.0 * s, c.y - 8.0 * s),
                    egui::pos2(c.x + 8.0 * s, c.y + 8.0 * s),
                ],
                egui::Stroke::new(2.5 * s, color),
            );
        }
        Icon::Up | Icon::Down => {
            // Chevron (drawn, so no font glyph is needed).
            let dir = if matches!(icon, Icon::Up) { -1.0 } else { 1.0 };
            painter.add(egui::Shape::line(
                vec![
                    egui::pos2(c.x - 7.0 * s, c.y - dir * 3.5 * s),
                    egui::pos2(c.x, c.y + dir * 4.5 * s),
                    egui::pos2(c.x + 7.0 * s, c.y - dir * 3.5 * s),
                ],
                egui::Stroke::new(2.2 * s, color),
            ));
        }
    }
    focus_ring(ui, &response, 10.0);
    let tooltip_ref = tooltip.as_ref();
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, sr_text(tooltip_ref))
    });
    response.on_hover_text(tooltip.as_ref())
}

fn toggle_button(
    ui: &mut egui::Ui,
    label: impl AsRef<str>,
    on: bool,
    tooltip: impl AsRef<str>,
) -> egui::Response {
    toggle_button_sized(ui, label, on, tooltip, 0.0)
}

fn toggle_button_sized(
    ui: &mut egui::Ui,
    label: impl AsRef<str>,
    on: bool,
    tooltip: impl AsRef<str>,
    min_width: f32,
) -> egui::Response {
    let button = egui::Button::new(egui::RichText::new(label.as_ref()).size(11.0).color(if on {
        ACCENT
    } else {
        MUTED
    }))
    .fill(if on {
        egui::Color32::from_rgba_unmultiplied(0xb4, 0x9b, 0xff, 28)
    } else {
        egui::Color32::TRANSPARENT
    })
    .stroke(egui::Stroke::new(
        1.0_f32,
        if on { ACCENT_STRONG } else { LINE },
    ))
    .rounding(egui::Rounding::same(10.0))
    // Never wider than the column on offer: a fixed 96/124-wide
    // button in a narrower column expands the whole side panel
    // past the window edge instead of shrinking.
    .min_size(egui::vec2(fit_width(min_width, ui.available_width()), 36.0));
    sr_toggle(ui.add(button), label.as_ref(), on).on_hover_text(tooltip.as_ref())
}

fn heart_button(ui: &mut egui::Ui, filled: bool, tooltip: impl AsRef<str>) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::click());
    let c = rect.center();
    let scale = 0.62f32;
    let points: Vec<egui::Pos2> = (0..=40)
        .map(|i| {
            let t = i as f32 / 40.0 * std::f32::consts::TAU;
            let x = 16.0 * t.sin().powi(3);
            let y =
                13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
            egui::pos2(c.x + x * scale, c.y - y * scale + 1.0)
        })
        .collect();
    let color = if filled {
        DANGER
    } else if response.hovered() {
        ACCENT
    } else {
        QUIET
    };
    if filled {
        ui.painter().add(egui::Shape::convex_polygon(
            points,
            color,
            egui::Stroke::NONE,
        ));
    } else {
        ui.painter().add(egui::Shape::closed_line(
            points,
            egui::Stroke::new(1.4_f32, color),
        ));
    }
    focus_ring(ui, &response, 10.0);
    sr_toggle(response, tooltip.as_ref(), filled).on_hover_text(tooltip.as_ref())
}

/// Map an EQ gain (-12..=+12 dB) to a y coordinate inside `rect`.
fn eq_gain_to_y(gain: f32, rect: egui::Rect) -> f32 {
    let t = (gain.clamp(-12.0, 12.0) + 12.0) / 24.0;
    rect.bottom() - t * rect.height()
}

/// Inverse of `eq_gain_to_y`.
fn eq_y_to_gain(y: f32, rect: egui::Rect) -> f32 {
    let t = ((rect.bottom() - y) / rect.height()).clamp(0.0, 1.0);
    t * 24.0 - 12.0
}

/// Vertical EQ slider: draggable knob = manual gain, mint diamond marker =
/// effective gain (manual + Auto EQ), mint segment between them. This makes
/// Auto EQ movement visible instead of leaving knobs apparently frozen.
fn eq_slider(
    ui: &mut egui::Ui,
    manual: &mut f32,
    effective: f32,
    auto_on: bool,
    sr_label: &str,
) -> egui::Response {
    // Shrink with the column on narrow windows instead of forcing
    // the 5-band rack wider than the side panel.
    let width = fit_width(36.0, ui.available_width());
    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(width, 104.0), egui::Sense::click_and_drag());
    let rail = egui::Rect::from_center_size(rect.center(), egui::vec2(6.0, rect.height() - 16.0));
    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let value = eq_y_to_gain(pos.y, rail).round().clamp(-12.0, 12.0);
            if (value - *manual).abs() > f32::EPSILON {
                *manual = value;
                response.mark_changed();
            }
        }
    }
    // Arrow keys / screen-reader adjustment in 1 dB steps (the same
    // granularity as dragging, which rounds to whole dB).
    let (steps, set_value) = slider_keyboard(ui, &response, true, -12.0..=12.0);
    let keyboard_value = set_value
        .map(|v| (v as f32).round())
        .or_else(|| (steps != 0).then_some(*manual + steps as f32));
    if let Some(value) = keyboard_value {
        let value = value.clamp(-12.0, 12.0);
        if (value - *manual).abs() > f32::EPSILON {
            *manual = value;
            response.mark_changed();
        }
    }
    let painter = ui.painter();
    painter.rect_filled(
        rail,
        egui::Rounding::same(3.0),
        egui::Color32::from_rgb(0x2a, 0x28, 0x3a),
    );
    // Centre (0 dB) tick.
    let zero_y = eq_gain_to_y(0.0, rail);
    painter.line_segment(
        [
            egui::pos2(rect.center().x - 8.0, zero_y),
            egui::pos2(rect.center().x + 8.0, zero_y),
        ],
        egui::Stroke::new(1.0_f32, QUIET),
    );
    let manual_y = eq_gain_to_y(*manual, rail);
    if auto_on {
        let effective_y = eq_gain_to_y(effective, rail);
        // Mint segment from manual to effective + diamond marker.
        painter.line_segment(
            [
                egui::pos2(rect.center().x, manual_y),
                egui::pos2(rect.center().x, effective_y),
            ],
            egui::Stroke::new(4.0_f32, MINT),
        );
        let c = egui::pos2(rect.center().x, effective_y);
        painter.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(c.x, c.y - 7.0),
                egui::pos2(c.x + 7.0, c.y),
                egui::pos2(c.x, c.y + 7.0),
                egui::pos2(c.x - 7.0, c.y),
            ],
            MINT,
            egui::Stroke::NONE,
        ));
    }
    // Manual knob.
    let knob = egui::pos2(rect.center().x, manual_y);
    painter.circle_filled(knob, 7.0, SURFACE_RAISED);
    painter.circle_stroke(
        knob,
        7.0,
        egui::Stroke::new(
            1.5_f32,
            if response.hovered() || response.has_focus() {
                ACCENT
            } else {
                TEXT
            },
        ),
    );
    focus_ring(ui, &response, 10.0);
    sr_slider(response, sr_label, *manual as f64)
}

/// Effective Bass/Width/Reverb come straight from `Params`
/// (`effective_bass` / `effective_width` / `effective_reverb`), which
/// apply the same precedence as the audio path: Bass adds an auto dB
/// offset to the manual base, Width multiplies the manual base by an
/// auto factor, Reverb adds auto room under the manual amount. The UI
/// only displays those values; it never recomputes them.
struct FxRowLabels {
    effective_tip: String,
    slider_tip: String,
}

/// One Bass/Width/Reverb row: name + effective readout, a slider whose
/// knob is the manual base, a mint diamond at the effective value
/// (after Auto EQ's per-song correction) with a mint segment between
/// them, and a "You X · Auto Y" caption while Auto EQ is on.
/// `effective` is supplied by `Params` so the display always matches
/// what the audio path applies. `format` renders a value with its unit.
#[allow(clippy::too_many_arguments)]
fn fx_range_row(
    rtl: bool,
    ui: &mut egui::Ui,
    label: &str,
    sr_name: &str,
    manual: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    effective: f32,
    auto_caption: Option<String>,
    labels: &FxRowLabels,
    format: impl Fn(f32) -> String,
) -> bool {
    let auto_on = auto_caption.is_some();
    let auto_active = auto_on && (effective - *manual).abs() > 0.05;
    header_row(rtl, ui, |ui| {
        sr_label(
            ui.label(egui::RichText::new(label).size(12.0).strong().color(TEXT)),
            sr_name,
        );
        let trailing = if rtl {
            egui::Layout::left_to_right(egui::Align::Center)
        } else {
            egui::Layout::right_to_left(egui::Align::Center)
        };
        ui.with_layout(trailing, |ui| {
            ui.label(
                egui::RichText::new(format(effective))
                    .size(12.0)
                    .strong()
                    .color(if auto_active { MINT } else { TEXT }),
            )
            .on_hover_text(&labels.effective_tip);
        });
    });
    let width = ui.available_width();
    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(width, 36.0), egui::Sense::click_and_drag());
    let track = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 10.0, rect.center().y - 3.0),
        egui::pos2(rect.right() - 10.0, rect.center().y + 3.0),
    );
    let value_to_x = |v: f32| {
        let t = (v - range.start()) / (range.end() - range.start());
        track.left() + t.clamp(0.0, 1.0) * track.width()
    };
    if response.dragged() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
            let value = (range.start() + t * (range.end() - range.start()))
                .round()
                .clamp(*range.start(), *range.end());
            if (value - *manual).abs() > f32::EPSILON {
                *manual = value;
                response.mark_changed();
            }
        }
    }
    // Arrow keys / screen-reader adjustment. Steps match the drag
    // granularity (whole units; 5 for the wide Width range).
    let step = if range.end() - range.start() > 100.0 {
        5.0
    } else {
        1.0
    };
    let (steps, set_value) = slider_keyboard(
        ui,
        &response,
        false,
        *range.start() as f64..=*range.end() as f64,
    );
    let keyboard_value = set_value
        .map(|v| (v as f32).round())
        .or_else(|| (steps != 0).then_some(*manual + steps as f32 * step));
    if let Some(value) = keyboard_value {
        let value = value.clamp(*range.start(), *range.end());
        if (value - *manual).abs() > f32::EPSILON {
            *manual = value;
            response.mark_changed();
        }
    }
    let painter = ui.painter();
    painter.rect_filled(
        track,
        egui::Rounding::same(3.0),
        egui::Color32::from_rgb(0x2e, 0x2b, 0x40),
    );
    // Filled portion up to the manual base.
    let manual_x = value_to_x(*manual);
    let filled = egui::Rect::from_min_max(track.min, egui::pos2(manual_x, track.bottom()));
    painter.rect_filled(filled, egui::Rounding::same(3.0), ACCENT_STRONG);
    if auto_on {
        // Mint segment manual -> effective + diamond marker, like the
        // EQ bands, so the per-song correction is visible at a glance.
        let effective_x = value_to_x(effective);
        painter.line_segment(
            [
                egui::pos2(manual_x, rect.center().y),
                egui::pos2(effective_x, rect.center().y),
            ],
            egui::Stroke::new(5.0_f32, MINT),
        );
        let c = egui::pos2(effective_x, rect.center().y);
        painter.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(c.x, c.y - 8.0),
                egui::pos2(c.x + 8.0, c.y),
                egui::pos2(c.x, c.y + 8.0),
                egui::pos2(c.x - 8.0, c.y),
            ],
            MINT,
            egui::Stroke::NONE,
        ));
    }
    // Manual knob on top.
    let knob = egui::pos2(manual_x, rect.center().y);
    painter.circle_filled(knob, 8.5, SURFACE_RAISED);
    painter.circle_stroke(
        knob,
        8.5,
        egui::Stroke::new(
            1.75_f32,
            if response.hovered() || response.dragged() {
                ACCENT
            } else {
                TEXT
            },
        ),
    );
    painter.circle_filled(knob, 3.0, ACCENT);
    focus_ring(ui, &response, 10.0);
    let response = sr_slider(response, sr_name, *manual as f64);
    let changed = response.on_hover_text(&labels.slider_tip).changed();
    if let Some(caption) = auto_caption {
        header_row(rtl, ui, |ui| {
            sr_label(
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(caption.as_str())
                            .size(10.5)
                            .color(if auto_active { MINT } else { QUIET }),
                    )
                    .wrap(),
                ),
                &caption,
            );
        });
    }
    changed
}

fn setup_style(ctx: &egui::Context) {
    // Vazirmatn (embedded, OFL) covers Latin + Persian/Arabic track names;
    // egui's bundled fonts remain as fallback for symbols/emoji.
    // Only the embedded Vazirmatn: egui's bundled default fonts (Ubuntu,
    // Hack, Noto Emoji, ~1.1 MB) are not compiled in, which keeps the
    // binary and resident memory smaller. Vazirmatn covers Latin, Persian/
    // Arabic (including presentation forms) and the symbols the UI uses.
    let mut fonts = egui::FontDefinitions::empty();
    fonts.font_data.insert(
        "Vazirmatn".to_string(),
        egui::FontData::from_static(include_bytes!("../assets/Vazirmatn-Regular.ttf")),
    );
    fonts.families.insert(
        egui::FontFamily::Proportional,
        vec!["Vazirmatn".to_string()],
    );
    fonts
        .families
        .insert(egui::FontFamily::Monospace, vec!["Vazirmatn".to_string()]);
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = egui::Color32::from_rgb(0x0b, 0x0b, 0x12);
    visuals.faint_bg_color = SURFACE_RAISED;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT_DEEP;
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, ACCENT);
    visuals.hyperlink_color = ACCENT;
    visuals.widgets.noninteractive.bg_fill = SURFACE;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, LINE);
    visuals.widgets.inactive.bg_fill = SURFACE_RAISED;
    visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(0x2e, 0x2b, 0x40);
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, LINE);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.25_f32, MUTED);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(0x2b, 0x29, 0x3d);
    visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(0x2e, 0x2b, 0x40);
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT_STRONG);
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.25_f32, ACCENT);
    visuals.widgets.active.bg_fill = ACCENT_DEEP;
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.5_f32, TEXT);
    visuals.widgets.open.bg_fill = SURFACE_RAISED;
    visuals.widgets.open.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT_STRONG);
    visuals.window_rounding = egui::Rounding::same(16.0);
    visuals.menu_rounding = egui::Rounding::same(12.0);
    // Dialog/queue windows (egui::Window) must wear the Samava
    // palette too: the title bar paints widgets.open.weak_bg_fill
    // (a warm stock grey) and the frame strokes window_stroke.
    visuals.window_stroke = egui::Stroke::new(1.0_f32, LINE);
    visuals.widgets.open.weak_bg_fill = SURFACE_RAISED;
    visuals.widgets.noninteractive.weak_bg_fill = SURFACE_RAISED;
    visuals.window_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 10.0),
        blur: 28.0,
        spread: 0.0,
        color: egui::Color32::from_black_alpha(110),
    };
    visuals.popup_shadow = visuals.window_shadow;
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    // Minimum pointer target for egui's own widgets (checkboxes,
    // combo box, slider handles): 18pt default is hard to hit.
    style.spacing.interact_size = egui::vec2(40.0, 32.0);
    style.spacing.slider_width = 190.0;
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(13.5));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(12.5));
    style
        .text_styles
        .insert(egui::TextStyle::Small, egui::FontId::proportional(11.0));
    ctx.set_style(style);
}

/// The open-playlist id to restore/use, if that playlist still exists.
fn valid_open_playlist(playlists: &[Playlist], open: Option<String>) -> Option<String> {
    open.filter(|id| playlists.iter().any(|p| &p.id == id))
}

/// Strip line breaks from a value written into an .m3u8 file: a title or
/// artist tag containing a newline would otherwise corrupt the format
/// (and could inject fake entries).
fn sanitize_m3u_field(value: &str) -> String {
    sanitize_m3u_text(value).trim().to_string()
}

/// `sanitize_m3u_field` without the trim, for the path line:
/// leading/trailing spaces can be part of a real file name
/// ("song.mp3 "), and trimming rewrote the exported entry to a
/// different (or missing) file for players that preserve them.
fn sanitize_m3u_path(value: &str) -> String {
    sanitize_m3u_text(value)
}

fn sanitize_m3u_text(value: &str) -> String {
    // Every control character, not just line breaks: a NUL in a tag
    // would make the re-imported line be skipped as corrupt.
    let mut out = String::with_capacity(value.len());
    let mut in_control_run = false;
    for c in value.chars() {
        if core::is_unsafe_label_char(c) {
            if !in_control_run {
                out.push(' ');
            }
            in_control_run = true;
        } else {
            out.push(c);
            in_control_run = false;
        }
    }
    out
}

/// A playlist name safe to use as an export file name on every OS
/// (path separators and Windows-reserved characters removed).
fn sanitize_export_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(
                c,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\n' | '\r'
            ) || (c as u32) < 0x20
                || c == '\u{7f}'
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim().to_string();
    if core::is_effectively_blank(&cleaned) {
        return "Playlist".to_string();
    }
    // Cap, then re-trim: the cap can leave a trailing dot/space that
    // Windows silently strips (changing the name the user picked).
    let mut cleaned: String = cleaned.chars().take(80).collect();
    // 80 chars is not a byte bound: 80 emoji are 320 bytes, past the
    // 255-byte filename limit of every common filesystem (the export
    // dialog would fail or silently truncate). Cap the bytes too,
    // leaving room for ".m3u8" and a possible reserved-name prefix.
    while cleaned.len() > 240 {
        cleaned.pop();
    }
    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
    if core::is_effectively_blank(&cleaned) {
        return "Playlist".to_string();
    }
    // Windows reserved device names are unusable with any extension
    // ("CON.m3u8" cannot be created); prefix instead of failing.
    // Windows also treats the superscript spellings (COM\u{b9},
    // LPT\u{b2}, COM\u{b3}) as the reserved device names.
    let stem: String = cleaned
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .map(|c| match c {
            '\u{b9}' => '1',
            '\u{b2}' => '2',
            '\u{b3}' => '3',
            c => c.to_ascii_uppercase(),
        })
        .collect();
    if matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            // Also reserved on modern Windows: the zero ports and
            // the console devices (with any extension, like CON).
            | "COM0"
            | "LPT0"
            | "CONIN$"
            | "CONOUT$"
    ) {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

/// Decode an .m3u/.m3u8 file: UTF-16 (with BOM, common from Windows
/// players) and UTF-8 are handled; other legacy encodings degrade to
/// lossy UTF-8 so ASCII paths still import instead of failing outright.
fn decode_playlist_bytes(bytes: &[u8]) -> String {
    // UTF-32 first (Android parity): its LE BOM starts with the
    // UTF-16LE BOM, and reading it as UTF-16 yields a NUL after
    // every character, so every entry line would be skipped.
    for (bom, little_endian) in [
        ([0xff, 0xfe, 0x00, 0x00], true),
        ([0x00, 0x00, 0xfe, 0xff], false),
    ] {
        if let Some(rest) = bytes.strip_prefix(&bom) {
            return rest
                .as_chunks::<4>()
                .0
                .iter()
                .map(|quad| {
                    let value = if little_endian {
                        u32::from_le_bytes(*quad)
                    } else {
                        u32::from_be_bytes(*quad)
                    };
                    char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER)
                })
                .collect();
        }
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && (bytes[i + 1] as char).is_ascii_hexdigit()
            && (bytes[i + 2] as char).is_ascii_hexdigit()
        {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("0");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(b'%'));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// M3U import bounds: a hostile/corrupt playlist must not allocate
/// unbounded memory or create an unbounded playlist.
const MAX_M3U_BYTES: u64 = 16 * 1024 * 1024;

/// Read an .m3u/.m3u8 file with the size cap enforced by the read
/// itself (`storage::read_bounded`: regular files only, at most
/// cap+1 bytes allocated). A metadata pre-check + `fs::read` left
/// two holes: a picked FIFO/device (metadata length 0) blocked or
/// streamed forever on the UI thread, and a file growing between
/// stat and read was allocated whole before the length filter ran.
/// `Err(true)` means "too large", `Err(false)` any other failure.
fn read_m3u_file(path: &Path) -> Result<Vec<u8>, bool> {
    if std::fs::metadata(path)
        .map(|m| m.is_file() && m.len() > MAX_M3U_BYTES)
        .unwrap_or(false)
    {
        return Err(true);
    }
    match storage::read_bounded(path, MAX_M3U_BYTES) {
        Ok(bytes) if (bytes.len() as u64) <= MAX_M3U_BYTES => Ok(bytes),
        Ok(_) => Err(true), // grew past the cap while reading
        Err(_) => Err(false),
    }
}
const MAX_M3U_ENTRIES: usize = 20_000;
const MAX_M3U_LINE_BYTES: usize = 4096;
const MAX_M3U_TITLE_CHARS: usize = 300;

struct M3uParse {
    entries: Vec<(PathBuf, Option<String>)>,
    /// True when entries beyond MAX_M3U_ENTRIES were dropped.
    truncated: bool,
}

/// Render a playlist as .m3u8 text with real EXTINF durations
/// (whole seconds) where known, -1 where not. Fields are sanitized
/// so a tag containing a newline cannot inject fake entries.
fn format_m3u_export(
    playlist: &Playlist,
    duration_of: &dyn Fn(&SharedPath) -> Option<f64>,
) -> String {
    // UTF-8 BOM: without it, Windows players that assume ANSI for
    // .m3u8 mangle Persian/non-ASCII paths on re-import. Our own
    // parser (and every spec-compliant one) skips the BOM.
    let mut text = String::from("\u{feff}#EXTM3U\n");
    for track in &playlist.tracks {
        let seconds = duration_of(&track.path)
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| d.round().min(30.0 * 24.0 * 3600.0) as i64)
            .unwrap_or(-1);
        text.push_str(&format!(
            "#EXTINF:{seconds},{} - {}\n{}\n",
            sanitize_m3u_field(&track.artist),
            sanitize_m3u_field(&track.title),
            sanitize_m3u_path(&track.path.to_string_lossy())
        ));
    }
    text
}

/// Merge an EXTINF title into the labels a filename guess gave a
/// saved playlist entry. The EXTINF song title always applies --
/// it is more specific than the filename ("Snowman (Live)" over
/// "Snowman") -- but a bare EXTINF title carries no artist, so it
/// must not erase a filename artist guess with the "Local audio"
/// sentinel. "Artist - Title" EXTINF replaces both.
fn apply_extinf_labels(saved_artist: &str, extinf_title: &str) -> (String, String) {
    let (artist, song) = core::split_artist_title(extinf_title);
    if artist != "Local audio" || saved_artist == "Local audio" {
        (artist, song)
    } else {
        (saved_artist.to_string(), song)
    }
}

/// The URI scheme of a playlist line, if it has one: `http` in
/// `http://…`, `data` in `data:…`. A Windows drive (`C:\…`, `C:/…`)
/// is a path, not a scheme, and returns None.
fn m3u_scheme(line: &str) -> Option<&str> {
    let colon = line.find(':')?;
    // "Live: Song.mp3" is a relative file name (legal on Unix), not
    // a URI: a scheme-specific part never starts with whitespace.
    if line[colon + 1..].starts_with(char::is_whitespace) {
        return None;
    }
    let scheme = &line[..colon];
    if scheme.len() == 1 && scheme.chars().all(|c| c.is_ascii_alphabetic()) {
        return None; // drive letter
    }
    let mut chars = scheme.chars();
    let valid = chars
        .next()
        .map(|c| c.is_ascii_alphabetic())
        .unwrap_or(false)
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then_some(scheme)
}

/// True for a network/device path spelling: UNC (`\\server\share`),
/// its forward-slash and mixed forms (`//server/share`, `/\server`),
/// and Windows device paths (`\\.\…`, `\\?\…`). An untrusted
/// playlist must never name one: merely stat-ing it on Windows
/// starts an SMB/WebDAV connection to that host (leaking the
/// user's NTLM handshake) — the opposite of fully offline — which
/// is exactly why `file://server/…` entries are already skipped.
/// A UNC path the user picks themselves in a file dialog is a
/// different, deliberate choice and is unaffected.
fn is_network_path_text(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2 && matches!(bytes[0], b'/' | b'\\') && matches!(bytes[1], b'/' | b'\\')
}

/// Parse .m3u/.m3u8 text into (path, EXTINF title) entries. Relative
/// paths resolve against the playlist's folder and local `file:` URIs
/// are decoded. Everything else with a scheme (http, https, rtsp,
/// ftp, smb, data, spotify, …) is skipped: Samava is fully offline
/// and a remote entry must never become a bogus relative path.
/// Entry count, line length and title length are bounded.
fn parse_m3u(text: &str, base: &Path) -> M3uParse {
    let mut entries: Vec<(PathBuf, Option<String>)> = Vec::new();
    let mut pending_title: Option<String> = None;
    let mut truncated = false;
    // Split on LF, CRLF and lone CR (old-Mac playlists): `lines()`
    // treats a CR-only file as one giant line, which then exceeded
    // the line cap and imported nothing at all. The empty piece
    // between CR and LF of a CRLF pair is skipped as a blank line.
    for line in text.split(['\n', '\r']) {
        if line.len() > MAX_M3U_LINE_BYTES {
            pending_title = None;
            continue;
        }
        let line = line.trim().trim_start_matches('\u{feff}').trim();
        if line.is_empty() {
            continue;
        }
        if line.contains('\0') {
            // A corrupt entry line: its EXTINF title must not
            // attach to the next, unrelated track.
            pending_title = None;
            continue;
        }
        // Case-insensitive: some players write "#extinf:".
        let extinf_rest = line
            .get(..8)
            .filter(|head| head.eq_ignore_ascii_case("#EXTINF:"))
            .map(|_| &line[8..]);
        if let Some(rest) = extinf_rest {
            pending_title = rest
                .split_once(',')
                .map(|(_, title)| {
                    title
                        .trim()
                        .chars()
                        .map(|c| {
                            if core::is_unsafe_label_char(c) {
                                ' '
                            } else {
                                c
                            }
                        })
                        .take(MAX_M3U_TITLE_CHARS)
                        .collect::<String>()
                        .trim()
                        .to_string()
                })
                .filter(|title| !title.is_empty());
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if is_network_path_text(line) {
            pending_title = None;
            continue;
        }
        // Directory entries (".", "..", "sub/..", also percent-encoded
        // in file: URIs) name folders, not tracks. Check the raw last
        // segment: Path::components() drops a trailing ".". Only a
        // file: URI segment is percent-decoded for this: a plain
        // entry literally named "%2e%2e" is a file, not "..".
        let last_segment = line
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default();
        let is_file_uri = m3u_scheme(line).is_some_and(|s| s.eq_ignore_ascii_case("file"));
        let last_segment = if is_file_uri {
            percent_decode(last_segment)
        } else {
            last_segment.to_string()
        };
        if matches!(last_segment.as_str(), "." | "..") {
            pending_title = None;
            continue;
        }
        let entry = match m3u_scheme(line) {
            None => {
                // Plain path. Playlists written on Windows use
                // backslashes; accept them as separators on other
                // systems too for relative entries.
                #[cfg(not(windows))]
                let line_owned;
                #[cfg(not(windows))]
                let line = if line.contains('\\') && !Path::new(line).is_absolute() {
                    line_owned = line.replace('\\', "/");
                    &line_owned
                } else {
                    line
                };
                let entry = PathBuf::from(line);
                if entry.is_absolute() {
                    entry
                } else {
                    base.join(entry)
                }
            }
            Some(scheme) if scheme.eq_ignore_ascii_case("file") => {
                // file:///path, file:/path, file://localhost/path,
                // file:///C:/path. A non-local host is not a local
                // file and is skipped, never made relative.
                let rest = &line[scheme.len() + 1..];
                let raw = if let Some(after) = rest.strip_prefix("//") {
                    // Host names are case-insensitive: LOCALHOST is
                    // still this machine, not a remote host to skip.
                    let localhost_path = after
                        .get(..9)
                        .filter(|host| host.eq_ignore_ascii_case("localhost"))
                        .and_then(|_| after.get(9..))
                        .filter(|local| local.starts_with('/'));
                    match localhost_path {
                        Some(local) => local,
                        None if after.starts_with('/') => after,
                        None => {
                            pending_title = None;
                            continue;
                        }
                    }
                } else {
                    rest
                };
                // Query/fragment are URL syntax, not part of the
                // file name (a literal '#'/'?' arrives percent-
                // encoded) -- same rule as CLI file: arguments.
                let raw = raw.split(['?', '#']).next().unwrap_or_default();
                if raw.is_empty() {
                    pending_title = None;
                    continue;
                }
                let decoded = percent_decode(raw);
                if is_network_path_text(&decoded) {
                    pending_title = None;
                    continue;
                }
                #[cfg(windows)]
                let decoded = decoded
                    .strip_prefix('/')
                    .filter(|d| d.as_bytes().get(1) == Some(&b':'))
                    .map(|d| d.to_string())
                    .unwrap_or(decoded);
                let entry = PathBuf::from(decoded);
                if entry.is_absolute() {
                    entry
                } else {
                    base.join(entry)
                }
            }
            Some(_) => {
                pending_title = None;
                continue;
            }
        };
        // "." / ".." / "sub/.." entries resolve to directories (the
        // playlist folder or its parent), not tracks; "/" has no file
        // name. Reject lexically before normalization hides that.
        if entry.file_name().is_none()
            || matches!(
                entry.components().next_back(),
                Some(std::path::Component::CurDir | std::path::Component::ParentDir)
            )
        {
            pending_title = None;
            continue;
        }
        let entry = storage::normalize_path(&entry);
        if entry.as_os_str().is_empty() || entry.file_name().is_none() {
            pending_title = None;
            continue;
        }
        if entries.len() >= MAX_M3U_ENTRIES {
            truncated = true;
            break;
        }
        entries.push((entry, pending_title.take()));
    }
    M3uParse { entries, truncated }
}

/// Rename one playlist in place: trimmed, capped like
/// creation/sanitize (80 chars), empty names rejected, unknown id and
/// unchanged name are no-ops. True when the name changed.
/// Playlist-name rules shared by create/rename/import: control
/// characters (pasted newlines/tabs) become spaces, trimmed, capped
/// at 80 chars with no trailing space left by the cap.
fn clean_playlist_name(name: &str) -> String {
    // Cap before collecting (a huge paste must not be copied whole
    // to keep 80 chars); leading whitespace/control chars are
    // skipped first so the cap counts what trim-then-take counted.
    let cleaned: String = name
        .chars()
        .skip_while(|c| core::is_blank_char(*c))
        .map(|c| {
            if core::is_unsafe_label_char(c) {
                ' '
            } else {
                c
            }
        })
        .take(80)
        .collect::<String>()
        .trim_end()
        .to_string();
    // Invisible-only names (ZWNJ/NBSP) are blank, not a name.
    if core::is_effectively_blank(&cleaned) {
        String::new()
    } else {
        cleaned
    }
}

/// Name for a newly created playlist: the cleaned user name, or
/// "<default> N" when blank. `default_base` must be the logical
/// (unshaped) string; shaping is a display-time concern.
fn playlist_name_or_default(name: &str, default_base: &str, existing: usize) -> String {
    let cleaned = clean_playlist_name(name);
    if cleaned.is_empty() {
        format!("{default_base} {}", existing + 1)
    } else {
        cleaned
    }
}

fn apply_playlist_rename(playlists: &mut [Playlist], playlist_id: &str, name: &str) -> bool {
    let name = clean_playlist_name(name);
    if name.is_empty() {
        return false;
    }
    let Some(playlist) = playlists.iter_mut().find(|p| p.id == playlist_id) else {
        return false;
    };
    if playlist.name == name {
        return false;
    }
    playlist.name = name;
    true
}

/// Build the path -> index map for a track list.
fn index_tracks(tracks: &[Track]) -> HashMap<SharedPath, usize> {
    tracks
        .iter()
        .enumerate()
        .map(|(index, track)| (track.path.clone(), index))
        .collect()
}
/// Order library indices for display. Natural numeric ordering
/// ("Track 2" before "Track 10", core::sort_key) with deterministic
/// tie-breakers: equal titles order by artist then album, equal
/// sizes by title then artist — never by raw folder-walk order,
/// which is filesystem-dependent and made the same library list
/// differently on different machines / after a re-import.
fn sort_track_indices(tracks: &[Track], indices: &mut [usize], mode: SortMode) {
    match mode {
        SortMode::Title => indices.sort_by_cached_key(|&i| {
            (
                core::sort_key(&tracks[i].title),
                core::sort_key(&tracks[i].artist),
                core::sort_key(&tracks[i].album),
            )
        }),
        SortMode::Artist => indices.sort_by_cached_key(|&i| {
            (
                core::sort_key(&tracks[i].artist),
                core::sort_key(&tracks[i].album),
                core::sort_key(&tracks[i].title),
            )
        }),
        SortMode::Size => indices.sort_by_cached_key(|&i| {
            (
                std::cmp::Reverse(tracks[i].size),
                core::sort_key(&tracks[i].title),
                core::sort_key(&tracks[i].artist),
            )
        }),
        // added_seq is unique per track, so no tie-breaker needed.
        SortMode::RecentlyAdded => {
            indices.sort_by(|&a, &b| tracks[b].added_seq.cmp(&tracks[a].added_seq))
        }
    }
}

/// Path -> (probed title, probed artist); `None` per field means
/// no tag was found for it.
type PlaylistNameUpdates = HashMap<SharedPath, (Option<Arc<str>>, Option<Arc<str>>)>;

/// Apply probed tag labels to saved playlist entries. `None` means
/// "no tag for this field" and leaves the saved label (EXTINF or an
/// earlier tag) untouched — a filename guess must never overwrite
/// it. Handles are shared, not copied.
fn apply_playlist_name_updates(playlists: &mut [Playlist], updates: &PlaylistNameUpdates) {
    for playlist in playlists.iter_mut() {
        for saved in playlist.tracks.iter_mut() {
            if let Some((title, artist)) = updates.get(&saved.path) {
                if let Some(title) = title {
                    saved.title = title.clone();
                }
                if let Some(artist) = artist {
                    saved.artist = artist.clone();
                }
            }
        }
    }
}

/// Recursive folder walk for imports. Hidden entries below the
/// picked root are pruned: importing a home folder or drive root
/// must not pull in `.Trash-1000`, `.cache`, `.git` test fixtures
/// or macOS AppleDouble sidecars (`._Song.mp3`, which is not audio
/// at all and only ever showed up as an unplayable duplicate row).
/// The root itself is always walked, even when it is hidden, and
/// explicitly picked/dropped hidden files still import — only
/// folder scans skip them. Symlinked directories are not descended
/// (loop safety); symlinked files are yielded.
fn walk_import_dir(root: &Path) -> impl Iterator<Item = walkdir::DirEntry> {
    walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || !entry
                    .file_name()
                    .to_str()
                    .map(|name| name.starts_with('.'))
                    // Non-UTF-8 name: lossy form still shows a
                    // leading dot (AppleDouble /
                    // hidden), which must prune like any hidden name
                    // instead of importing as an unplayable row.
                    .unwrap_or_else(|| {
                        entry.file_name().to_string_lossy().starts_with('.')
                    })
        })
        .filter_map(|entry| entry.ok())
}

fn is_audio_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Prepare one track for insertion: normalize, stat, split the file
/// stem into the filename-guess artist/title, build the search text.
/// Runs on the import worker for folder imports (no UI-thread stats),
/// and inline for small internal imports. None when not a real file.
fn prepare_track(path: SharedPath) -> Option<PreparedTrack> {
    // Already-normalized handles (restore, playlist, M3U entries)
    // keep their allocation, so the library track shares the
    // playlist/favorite handle it came from.
    let path = path.normalized();
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let stem = path
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (artist, title) = core::split_artist_title(&stem);
    let search_text = build_search_text(&title, &artist, "", &path);
    Some(PreparedTrack {
        path,
        title: shared_label(title),
        artist: shared_label(artist),
        size: metadata.len(),
        mtime_ns: metadata.modified().ok().and_then(storage::system_time_ns),
        search_text,
    })
}

/// Background import worker: walks folders recursively and prepares
/// tracks in batches, so adding a huge folder never freezes the UI.
/// The bounded result channel applies backpressure — the worker
/// cannot run unboundedly ahead of the UI inserting tracks.
/// Explicitly picked/dropped files are attempted even with an unknown
/// extension (decoder probes by content); folder entries must match
/// a known audio extension, exactly as the synchronous import did.
fn spawn_import_worker(generation: Arc<AtomicU64>) -> (Sender<ImportJob>, Receiver<ImportEvent>) {
    let (request_tx, request_rx) = channel::<ImportJob>();
    let (result_tx, result_rx) = sync_channel::<ImportEvent>(8);
    std::thread::Builder::new()
        .name("samava-import".to_string())
        .spawn(move || {
            while let Ok(job) = request_rx.recv() {
                let id = job.id;
                let saw_any = !job.paths.is_empty();
                // A panic walking one weird folder must not kill the
                // worker and silently swallow every later import.
                let tx = result_tx.clone();
                let generation = generation.clone();
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_import_job(job, &tx, &generation);
                }));
                if result_tx.send(ImportEvent::Done { id, saw_any }).is_err() {
                    break;
                }
            }
        })
        .ok();
    (request_tx, result_rx)
}

fn run_import_job(job: ImportJob, result_tx: &SyncSender<ImportEvent>, generation: &AtomicU64) {
    // Clear Library bumps the shared counter; a stale job stops
    // walking at the next entry instead of finishing a huge folder
    // whose batches would only be discarded.
    let cancelled = || generation.load(Ordering::Relaxed) != job.generation;
    const BATCH: usize = 128;
    let mut batch: Vec<PreparedTrack> = Vec::with_capacity(BATCH);
    let flush = |batch: &mut Vec<PreparedTrack>| -> bool {
        if batch.is_empty() {
            return true;
        }
        let tracks = std::mem::replace(batch, Vec::with_capacity(BATCH));
        result_tx
            .send(ImportEvent::Batch { id: job.id, tracks })
            .is_ok()
    };
    for path in &job.paths {
        if cancelled() {
            return;
        }
        if path.is_dir() {
            for entry in walk_import_dir(path) {
                if cancelled() {
                    return;
                }
                // Symlinked files count (see import_paths); linked
                // directories are not descended.
                if (entry.file_type().is_file()
                    || (entry.file_type().is_symlink() && entry.path().is_file()))
                    && is_audio_path(entry.path())
                {
                    if let Some(prepared) =
                        prepare_track(SharedPath::from_path_buf(entry.into_path()))
                    {
                        batch.push(prepared);
                        if batch.len() >= BATCH && !flush(&mut batch) {
                            return;
                        }
                    }
                }
            }
        } else if let Some(prepared) = prepare_track(path.clone()) {
            batch.push(prepared);
            if batch.len() >= BATCH && !flush(&mut batch) {
                return;
            }
        }
    }
    flush(&mut batch);
}

/// Rebuild (queue, queue_base, queue_pos) from the persisted context,
/// keeping only entries that reconnected (`exists`). The exact copy
/// at the persisted position is preferred when the track appears
/// twice. None when there is no usable persisted context, so the
/// caller can derive one.
fn restore_queue_context(
    context: &RestoreContext,
    last: &SharedPath,
    exists: &dyn Fn(&SharedPath) -> bool,
) -> Option<(Vec<SharedPath>, Vec<SharedPath>, usize)> {
    if context.queue.is_empty() {
        return None;
    }
    let mut queue: Vec<SharedPath> = Vec::new();
    let mut pos: Option<usize> = None;
    for (index, saved) in context.queue.iter().enumerate() {
        let path = saved.clone();
        if !exists(&path) {
            continue;
        }
        if index == context.pos && &path == last {
            pos = Some(queue.len());
        }
        queue.push(path);
    }
    let pos = match pos {
        Some(pos) => pos,
        None => queue.iter().position(|p| p == last)?,
    };
    let mut base: Vec<SharedPath> = context.base.iter().filter(|p| exists(p)).cloned().collect();
    if !base.iter().any(|p| p == last) {
        base = queue.clone();
    }
    Some((queue, base, pos))
}

fn strength_factor(name: &str) -> f32 {
    match name {
        "gentle" => analysis::STRENGTH_GENTLE,
        "strong" => analysis::STRENGTH_STRONG,
        _ => analysis::STRENGTH_BALANCED,
    }
}

/// Duration + embedded title/artist tags probed from container headers.
#[derive(Default)]
struct TrackInfo {
    duration: Option<f64>,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    /// Album artist is only a fallback when no track artist tag exists,
    /// regardless of the order tags appear in the file.
    album_artist: Option<String>,
}

/// Clean one tag label: control characters become spaces, length
/// capped at 300 chars like storage, invisible-only values (a
/// ZWNJ/BOM "title") are no label at all. Leading padding is
/// skipped before the cap so it cannot eat the whole budget and
/// discard the real text behind it.
fn clean_tag_value(value: &str) -> Option<String> {
    let cleaned: String = value
        .chars()
        .skip_while(|c| core::is_blank_char(*c))
        .map(|c| {
            if core::is_unsafe_label_char(c) {
                ' '
            } else {
                c
            }
        })
        .take(300)
        .collect::<String>()
        .trim()
        .to_string();
    (!core::is_effectively_blank(&cleaned)).then_some(cleaned)
}

/// Join a multi-value artist tag ("A", "B" -> "A, B"), de-duplicated
/// and capped like a single label.
fn join_tag_values(existing: &str, value: &str) -> String {
    if existing.split(", ").any(|part| part == value) {
        return existing.to_string();
    }
    let joined = format!("{existing}, {value}");
    joined
        .chars()
        .take(300)
        .collect::<String>()
        .trim_end_matches([' ', ','])
        .to_string()
}

/// Read title/artist/album tags from one metadata revision into
/// `info` (first revision wins per field). A multi-value tag
/// arrives as repeated Tag items (Vorbis ARTIST=A / ARTIST=B, ID3
/// multi-string): artist and album-artist values from the SAME
/// revision are joined, so search finds the track by either name
/// and the row shows both — previously only the first survived.
/// Values from a later revision never append to an earlier
/// revision's field (that is the same tag seen twice, not a duet).
fn read_metadata_tags(info: &mut TrackInfo, revision: &symphonia::core::meta::MetadataRevision) {
    use symphonia::core::meta::{StandardTagKey, Value};
    let mut artist_from_this_revision = false;
    let mut album_artist_from_this_revision = false;
    for tag in revision.tags() {
        let Value::String(value) = &tag.value else {
            continue;
        };
        let Some(value) = clean_tag_value(value) else {
            continue;
        };
        match tag.std_key {
            Some(StandardTagKey::TrackTitle) if info.title.is_none() => {
                info.title = Some(value);
            }
            Some(StandardTagKey::Artist) => match &mut info.artist {
                None => {
                    info.artist = Some(value);
                    artist_from_this_revision = true;
                }
                Some(existing) if artist_from_this_revision => {
                    *existing = join_tag_values(existing, &value);
                }
                _ => {}
            },
            Some(StandardTagKey::Album) if info.album.is_none() => {
                info.album = Some(value);
            }
            Some(StandardTagKey::AlbumArtist) => match &mut info.album_artist {
                None => {
                    info.album_artist = Some(value);
                    album_artist_from_this_revision = true;
                }
                Some(existing) if album_artist_from_this_revision => {
                    *existing = join_tag_values(existing, &value);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

/// Probe duration and metadata tags (ID3, Vorbis comments, MP4/iTunes,
/// FLAC, etc. via Symphonia) without decoding audio. Filename parsing is
/// only a fallback when tags are missing.
fn probe_track_info(path: &Path) -> TrackInfo {
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::{Limit, MetadataOptions};
    use symphonia::core::probe::Hint;
    let mut info = TrackInfo::default();
    // Regular files only: probing a FIFO/device would block this
    // worker (and every later probe) forever in File::open.
    // open_regular_file checks the opened handle (see storage.rs).
    let Ok(file) = storage::open_regular_file(path) else {
        return info;
    };
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    // This probe never reads pictures (cover art is extracted on
    // demand by cover.rs), so ask the demuxer not to materialise
    // them, and cap tag text well above anything the UI keeps
    // (labels are truncated to 300 chars below). Note: Symphonia
    // 0.5.5's metadata parsers currently ignore these limits, so
    // today this is intent/documentation; it becomes a real bound
    // the moment upstream honours them, at no behaviour change.
    let metadata_options = MetadataOptions {
        limit_metadata_bytes: Limit::Maximum(256 * 1024),
        limit_visual_bytes: Limit::Maximum(0),
    };
    let Ok(mut probed) = symphonia::default::get_probe().format(
        &hint,
        stream,
        &FormatOptions::default(),
        &metadata_options,
    ) else {
        return info;
    };
    if let Some(track) = probed.format.default_track() {
        let params = &track.codec_params;
        info.duration = match (params.n_frames, params.sample_rate) {
            (Some(frames), Some(rate)) if rate > 0 => Some(frames as f64 / rate as f64),
            _ => params.time_base.and_then(|tb| {
                params.n_frames.map(|f| {
                    let time = tb.calc_time(f);
                    time.seconds as f64 + time.frac
                })
            }),
        }
        // Finite and sane: a corrupt header can claim eons, which
        // would break the seek bar / time labels downstream.
        .filter(|d| d.is_finite() && *d > 0.0 && *d <= 30.0 * 24.0 * 3600.0);
    }
    if let Some(revision) = probed.metadata.get() {
        if let Some(revision) = revision.current() {
            read_metadata_tags(&mut info, revision);
        }
    }
    if info.title.is_none() || info.artist.is_none() || info.album.is_none() {
        if let Some(revision) = probed.format.metadata().current() {
            read_metadata_tags(&mut info, revision);
        }
    }
    if info.artist.is_none() {
        info.artist = info.album_artist.take();
    }
    info
}

/// Count missing files per playlist, stat-ing each distinct path
/// once however many playlists contain it (the same 10k library in
/// two playlists used to cost 20k stats). Counts are still per
/// playlist: a missing track in two playlists counts in both.
fn count_missing_with(job: &MissingJob, exists: &dyn Fn(&SharedPath) -> bool) -> MissingCounts {
    let mut known: HashMap<SharedPath, bool> = HashMap::new();
    job.iter()
        .map(|(id, paths)| {
            let missing = paths
                .iter()
                .filter(|path| !*known.entry((*path).clone()).or_insert_with(|| exists(path)))
                .count();
            (id.clone(), paths.len(), missing)
        })
        .collect()
}

fn count_missing(job: &MissingJob) -> MissingCounts {
    count_missing_with(job, &|path| path.is_file())
}

/// Background missing-count worker: one sweep at a time, waking the
/// UI when counts land so an idle/paused window updates without a
/// polling repaint. Both channels are bounded to a single sweep —
/// the app never queues a second while one is in flight.
fn spawn_missing_worker(
    wake: media_session::WakeFn,
) -> (SyncSender<MissingJob>, Receiver<MissingCounts>) {
    let (request_tx, request_rx) = sync_channel::<MissingJob>(1);
    let (result_tx, result_rx) = sync_channel::<MissingCounts>(1);
    std::thread::Builder::new()
        .name("samava-missing".to_string())
        .spawn(move || {
            while let Ok(job) = request_rx.recv() {
                // A panic stat-ing one weird path must not kill the
                // worker and silently freeze the counts forever;
                // report that sweep as all-present and keep going.
                let counts =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| count_missing(&job)))
                        .unwrap_or_else(|_| {
                            job.iter()
                                .map(|(id, paths)| (id.clone(), paths.len(), 0))
                                .collect()
                        });
                if result_tx.send(counts).is_err() {
                    break;
                }
                wake();
            }
        })
        .ok();
    (request_tx, result_rx)
}

/// Background worker that fills in track durations one file at a time, so
/// the library shows real times instead of --:-- without slowing startup
/// or keeping decoders alive.
fn spawn_duration_worker() -> (Sender<SharedPath>, Receiver<(SharedPath, TrackInfo)>) {
    let (request_tx, request_rx) = channel::<SharedPath>();
    // Bounded results: the UI drains at most 1024 per frame at an
    // 80-200 ms cadence, so an unbounded queue let a fast probe of a
    // 10k library pile thousands of TrackInfos in RAM ahead of it.
    // Backpressure parks the worker instead; the repaint cadence
    // while probes are outstanding guarantees the drain that frees it.
    let (result_tx, result_rx) = sync_channel::<(SharedPath, TrackInfo)>(2048);
    std::thread::Builder::new()
        .name("samava-duration".to_string())
        .spawn(move || {
            while let Ok(path) = request_rx.recv() {
                // A decoder panic on one corrupt file must not kill the
                // worker and silently stop all later duration/tag probing.
                let info = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    probe_track_info(&path)
                }))
                .unwrap_or_default();
                if result_tx.send((path, info)).is_err() {
                    break;
                }
            }
        })
        .ok();
    (request_tx, result_rx)
}

/// Queue one cover request unless already in flight. Returns
/// false (and marks nothing pending) when the bounded queue is
/// full or the worker is gone, so the next frame retries instead
/// of the pending set leaking an entry no result will clear.
fn queue_cover_request(
    tx: &SyncSender<SharedPath>,
    pending: &mut HashSet<SharedPath>,
    path: &SharedPath,
) -> bool {
    if pending.contains(path) {
        return false;
    }
    if tx.try_send(path.clone()).is_ok() {
        pending.insert(path.clone());
        true
    } else {
        false
    }
}

/// Background worker that extracts cover art one track at a time
/// (embedded picture, then folder art — see cover.rs). Separate from
/// the duration worker so a slow picture decode never delays tag
/// probing, and vice versa.
fn spawn_cover_worker(
    wake: media_session::WakeFn,
) -> (
    SyncSender<SharedPath>,
    Receiver<(SharedPath, Option<cover::CoverImage>)>,
) {
    // Bounded requests, matching the bounded results: at most a
    // cache-full of covers is ever queued, so skipping quickly
    // cannot bury the current track's art behind stale requests.
    let (request_tx, request_rx) = sync_channel::<SharedPath>(cover::CACHE_ENTRIES);
    // Bounded results: each image is up to 256x256 RGBA (256 KiB)
    // and the UI uploads at most 4 per frame, so rapid track
    // skipping must not queue an unbounded stack of decoded covers
    // (8 in flight = 2 MiB ceiling, matching the texture cache).
    let (result_tx, result_rx) =
        sync_channel::<(SharedPath, Option<cover::CoverImage>)>(cover::CACHE_ENTRIES);
    std::thread::Builder::new()
        .name("samava-cover".to_string())
        .spawn(move || {
            while let Ok(path) = request_rx.recv() {
                // A decoder panic on one corrupt picture must not
                // kill the worker; that track just gets the disc.
                let image = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    cover::extract_cover(&path)
                }))
                .ok()
                .flatten();
                if result_tx.send((path, image)).is_err() {
                    break;
                }
                wake();
            }
        })
        .ok();
    (request_tx, result_rx)
}

/// What the command line asked for. Paths are files, folders or
/// .m3u/.m3u8 playlists to open and play — this is what the Linux
/// `.desktop` entry's `Exec=Samava %F` (and its MimeType list) and
/// file-manager "Open With" rely on, so it must never silently
/// ignore its arguments.
#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Run(Vec<PathBuf>),
    Help,
    Version,
}

fn parse_cli_args<I>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    let mut paths = Vec::new();
    let mut only_paths = false;
    for arg in args {
        if !only_paths {
            match arg.to_str() {
                Some("--") => {
                    only_paths = true;
                    continue;
                }
                Some("-h" | "--help") => return Ok(CliAction::Help),
                Some("-V" | "--version") => return Ok(CliAction::Version),
                Some(text) if text.starts_with('-') && text.len() > 1 => {
                    return Err(format!(
                        "unknown option: {text}\nTry 'Samava --help' for usage."
                    ));
                }
                _ => {}
            }
        }
        // Non-UTF-8 paths survive: only the option check above needs
        // text, the path itself is kept as-is. A `file://` URL (what
        // some file managers / `xdg-open`-style launchers pass
        // instead of a plain path) is decoded to the path it names.
        paths.push(path_from_file_uri(&arg).unwrap_or_else(|| PathBuf::from(arg)));
    }
    Ok(CliAction::Run(paths))
}

const CLI_HELP: &str = "\
Samava — your music. Your sound. Offline.
A lightweight, fully offline native music player with a 5-band EQ,
bass, stereo width, reverb and Auto EQ.

Usage: Samava [OPTIONS] [FILE|FOLDER|PLAYLIST ...]

With no arguments Samava opens your library. Given audio files
(plain paths or file:// URLs), a folder, or an .m3u/.m3u8
playlist, it adds them to the library and
starts playing from the first track. If Samava is already running,
the files are opened in that window instead of a new one.

Options:
  -h, --help       Show this help and exit
  -V, --version    Show the version and exit
  --               Treat every following argument as a path

Owner / source: Samyar Bahrami — https://github.com/SAMYARBAHRAMI
";

/// Expand command-line paths for the open import: .m3u/.m3u8 files
/// become their entries (bounded read, same parser as playlist
/// import; no playlist is created — opening a playlist file plays
/// it). Everything else passes through untouched; missing/corrupt
/// entries are filtered later by the import worker / decoder, and
/// an unreadable or empty playlist simply contributes nothing.
fn expand_open_paths(paths: &[PathBuf]) -> Vec<SharedPath> {
    let mut expanded = Vec::new();
    for path in paths {
        let is_playlist = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("m3u") || ext.eq_ignore_ascii_case("m3u8"))
            .unwrap_or(false);
        // Only a regular file is expanded: a missing *.m3u path and a
        // folder named *.m3u pass through for the import worker
        // (which drops/walks them), and a FIFO/device passes through
        // to be dropped there instead of blocking startup here.
        if is_playlist && path.is_file() {
            // Bounded read (read_m3u_file): a playlist growing past
            // the cap between stat and read contributes nothing
            // instead of allocating unboundedly.
            if let Ok(bytes) = read_m3u_file(path) {
                let base = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                let parsed = parse_m3u(&decode_playlist_bytes(&bytes), &base);
                expanded.extend(
                    parsed
                        .entries
                        .into_iter()
                        .map(|(entry, _title)| SharedPath::from_path_buf(entry)),
                );
            }
        } else {
            expanded.push(SharedPath::from_path_buf(path.clone()));
        }
    }
    expanded
}

/// Resolve command-line paths against this process's working
/// directory. Required before forwarding to a running instance (its
/// working directory is unrelated to the shell/file manager that
/// launched us), and right for our own open too: a relative path
/// saved into a playlist would silently break on the next launch
/// from a different directory. Lexical only — no filesystem access,
/// symlinks untouched, duplicates and order preserved. Without a
/// readable working directory the paths pass through unchanged.
fn absolutize_paths(paths: Vec<PathBuf>, cwd: Option<&Path>) -> Vec<PathBuf> {
    let Some(cwd) = cwd else {
        return paths;
    };
    paths
        .into_iter()
        .map(|path| {
            if path.is_absolute() || path.as_os_str().is_empty() {
                path
            } else {
                cwd.join(path)
            }
        })
        .collect()
}

/// Decode a `file:` URL argument to the local path it names:
/// `file:///music/a%20b.mp3`, `file://localhost/music/a.mp3` and
/// `file:/music/a.mp3` (on Windows also `file:///C:/...` and
/// `file://server/share/...` as a UNC path). `None` for anything
/// else — plain paths, other schemes, a non-local host on Unix,
/// invalid percent-escapes — so the argument is then used verbatim
/// as a path, exactly as before.
fn path_from_file_uri(arg: &std::ffi::OsStr) -> Option<PathBuf> {
    let text = arg.to_str()?;
    let rest = text
        .get(..5)
        .filter(|scheme| scheme.eq_ignore_ascii_case("file:"))
        .map(|_| &text[5..])?;
    // Split authority from path: file://host/path, file:///path,
    // file:/path. A relative file:path is not a usable URL here.
    let (host, raw_path) = if let Some(after) = rest.strip_prefix("//") {
        let index = after.find('/')?;
        (&after[..index], &after[index..])
    } else if rest.starts_with('/') {
        ("", rest)
    } else {
        return None;
    };
    // Query/fragment are URL syntax, not part of the file name
    // (a literal '#'/'?' in a name arrives percent-encoded).
    let raw_path = raw_path.split(['?', '#']).next().unwrap_or_default();
    if raw_path.is_empty() {
        return None;
    }
    let decoded = percent_decode_bytes(raw_path)?;
    #[cfg(windows)]
    {
        let decoded = String::from_utf8(decoded).ok()?;
        if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
            // file:///C:/Music -> C:\\Music (drop the leading slash
            // before the drive letter).
            let path = decoded.strip_prefix('/').unwrap_or(&decoded);
            let mut chars = path.chars();
            let is_drive = matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
                && chars.next() == Some(':');
            if !is_drive {
                return None;
            }
            Some(PathBuf::from(path.replace('/', "\\")))
        } else {
            // file://server/share/... -> \\server\\share\\...
            Some(PathBuf::from(format!(
                "\\\\{host}{}",
                decoded.replace('/', "\\")
            )))
        }
    }
    #[cfg(not(windows))]
    {
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            if decoded.contains(&0) {
                return None;
            }
            Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
        }
        #[cfg(not(unix))]
        {
            Some(PathBuf::from(String::from_utf8(decoded).ok()?))
        }
    }
}

/// Percent-decode URL path bytes (`%20` -> space). `None` on a
/// malformed escape; `+` stays a literal plus (it is only a space
/// in query strings, not in paths).
fn percent_decode_bytes(text: &str) -> Option<Vec<u8>> {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(*bytes.get(index + 1)?)?;
            let low = hex(*bytes.get(index + 2)?)?;
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    Some(out)
}

/// Windows release builds use the GUI subsystem (no console window
/// on double-click), which also swallows `--help` / `--version` /
/// error output when run from a terminal. Attach to the parent
/// process's console for those messages only — and only when both
/// output handles are unset, so a redirected `Samava --help > file`
/// keeps writing to the file. AttachConsole exists since Windows
/// XP, so the Windows 7 legacy build is safe; failure (launched
/// from Explorer, no parent console) just leaves output unseen,
/// as before.
#[cfg(windows)]
fn attach_parent_console() {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: i32) -> i32;
        fn GetStdHandle(which: u32) -> *mut c_void;
    }
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5; // -11
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4; // -12
    const ATTACH_PARENT_PROCESS: i32 = -1;
    // SAFETY: plain kernel32 queries/calls with constant arguments.
    unsafe {
        let unset = |which: u32| {
            let handle = GetStdHandle(which);
            handle.is_null() || handle as isize == -1
        };
        if unset(STD_OUTPUT_HANDLE) && unset(STD_ERROR_HANDLE) {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

fn main() -> eframe::Result<()> {
    let open_paths = match parse_cli_args(std::env::args_os().skip(1)) {
        Ok(CliAction::Run(paths)) => paths,
        Ok(CliAction::Help) => {
            attach_parent_console();
            print!("{CLI_HELP}");
            use std::io::Write as _;
            let _ = std::io::stdout().flush();
            return Ok(());
        }
        Ok(CliAction::Version) => {
            attach_parent_console();
            println!("Samava {}", env!("CARGO_PKG_VERSION"));
            use std::io::Write as _;
            let _ = std::io::stdout().flush();
            return Ok(());
        }
        Err(message) => {
            attach_parent_console();
            eprintln!("Samava: {message}");
            std::process::exit(2);
        }
    };
    let open_paths = absolutize_paths(open_paths, std::env::current_dir().ok().as_deref());
    // Single instance: forward to the running Samava if there is one
    // (it raises its window and plays the paths); otherwise claim
    // primary. Any failure runs this launch as a normal instance —
    // see single_instance.rs. Help/version above never touch this,
    // so they work whether or not Samava is running.
    let instance = match single_instance::acquire(&open_paths) {
        single_instance::Outcome::Forwarded => return Ok(()),
        single_instance::Outcome::Primary(instance) => Some(instance),
        single_instance::Outcome::Unavailable => None,
    };
    let icon = egui::IconData {
        rgba: include_bytes!("../assets/samava_64.rgba").to_vec(),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            // Wayland app_id: must match the .desktop file basename
            // so the compositor finds Samava's icon/name for the
            // window instead of a generic placeholder.
            .with_app_id(APP_ID)
            .with_inner_size([1320.0, 860.0])
            // Corrected on the first frame for the actual monitor /
            // saved zoom (see min_inner_size_points in tick).
            .with_min_inner_size([MIN_WINDOW_LOGICAL.x, MIN_WINDOW_LOGICAL.y])
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(SamavaApp::new(cc, open_paths, instance)))),
    )
}

#[cfg(test)]
mod main_tests {
    use super::*;

    fn playlist(id: &str) -> Playlist {
        Playlist {
            id: id.to_string(),
            name: id.to_string(),
            tracks: Vec::new(),
        }
    }

    #[test]
    fn open_playlist_state_transitions() {
        let playlists = vec![playlist("a"), playlist("b")];
        // Open existing playlist: kept (restart persistence).
        assert_eq!(
            valid_open_playlist(&playlists, Some("b".to_string())),
            Some("b".to_string())
        );
        // Deleted playlist: falls back to library.
        assert_eq!(
            valid_open_playlist(&playlists, Some("gone".to_string())),
            None
        );
        // Nothing open: library.
        assert_eq!(valid_open_playlist(&playlists, None), None);
        assert_eq!(valid_open_playlist(&[], Some("a".to_string())), None);
    }

    #[test]
    fn cli_args_parse_paths_options_and_separator() {
        let parse = |args: &[&str]| {
            parse_cli_args(
                args.iter()
                    .map(std::ffi::OsString::from)
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(parse(&[]), Ok(CliAction::Run(Vec::new())));
        assert_eq!(
            parse(&["/music/a.mp3", "/music/b.flac"]),
            Ok(CliAction::Run(vec![
                PathBuf::from("/music/a.mp3"),
                PathBuf::from("/music/b.flac"),
            ]))
        );
        assert_eq!(parse(&["--help"]), Ok(CliAction::Help));
        assert_eq!(parse(&["-h"]), Ok(CliAction::Help));
        assert_eq!(parse(&["--version"]), Ok(CliAction::Version));
        assert_eq!(parse(&["-V"]), Ok(CliAction::Version));
        // Unknown options are an error, never silently ignored —
        // a typo must not look like a successful launch.
        assert!(parse(&["--bogus"]).is_err());
        assert!(parse(&["-x"]).is_err());
        // After `--`, dash-prefixed names are paths.
        assert_eq!(
            parse(&["--", "-song.mp3"]),
            Ok(CliAction::Run(vec![PathBuf::from("-song.mp3")]))
        );
        // A lone dash is a path, not an option.
        assert_eq!(parse(&["-"]), Ok(CliAction::Run(vec![PathBuf::from("-")])));
    }

    #[test]
    fn absolutize_paths_resolves_relative_keeps_rest() {
        let cwd = Path::new("/home/user/music");
        let paths = absolutize_paths(
            vec![
                PathBuf::from("song.mp3"),
                PathBuf::from("sub/آهنگ.flac"),
                PathBuf::from("/elsewhere/abs.mp3"),
                PathBuf::from("song.mp3"), // duplicates preserved
                PathBuf::from(".."),
                PathBuf::new(), // empty passes through (filtered later)
            ],
            Some(cwd),
        );
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/home/user/music/song.mp3"),
                PathBuf::from("/home/user/music/sub/آهنگ.flac"),
                PathBuf::from("/elsewhere/abs.mp3"),
                PathBuf::from("/home/user/music/song.mp3"),
                PathBuf::from("/home/user/music/.."),
                PathBuf::new(),
            ]
        );
        // No working directory: unchanged, never an error.
        let relative = vec![PathBuf::from("song.mp3")];
        assert_eq!(absolutize_paths(relative.clone(), None), relative);
    }

    #[test]
    fn expand_open_paths_expands_playlists_only() {
        let dir = std::env::temp_dir().join(format!("samava-open-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let playlist = dir.join("list.m3u8");
        std::fs::write(&playlist, "#EXTM3U\nsong one.mp3\nsub/two.flac\n").expect("write playlist");
        let plain = dir.join("plain.mp3");
        let missing_playlist = dir.join("gone.m3u");
        let expanded = expand_open_paths(&[
            plain.clone(),
            playlist,
            missing_playlist.clone(),
            dir.clone(),
        ]);
        let expanded: Vec<PathBuf> = expanded.iter().map(|p| p.as_path().to_path_buf()).collect();
        assert_eq!(
            expanded,
            vec![
                plain,
                dir.join("song one.mp3"),
                dir.join("sub/two.flac"),
                // A missing path passes through untouched (the import
                // worker filters it out, and a folder that happens
                // to be named *.m3u still gets walked); the folder
                // passes through for the import worker to walk.
                missing_playlist,
                dir.clone(),
            ]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_m3u_file_bounds_oversized_and_non_regular_files() {
        let dir = std::env::temp_dir().join(format!("samava-m3u-read-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Sparse oversized playlist: rejected as too large without
        // allocating it (set_len makes this instant, no 16 MiB write).
        let big = dir.join("big.m3u8");
        let file = std::fs::File::create(&big).expect("create big");
        file.set_len(MAX_M3U_BYTES + 1).expect("sparse len");
        drop(file);
        assert_eq!(read_m3u_file(&big), Err(true));
        // Directory / missing: plain failure, not "too large".
        assert_eq!(read_m3u_file(&dir), Err(false));
        assert_eq!(read_m3u_file(&dir.join("gone.m3u")), Err(false));
        // A FIFO picked as a playlist must fail fast, not hang the
        // UI thread in fs::read.
        #[cfg(unix)]
        {
            let fifo = dir.join("pipe.m3u8");
            let made = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if made {
                assert_eq!(read_m3u_file(&fifo), Err(false));
            }
        }
        // Ordinary playlist still reads whole.
        let small = dir.join("small.m3u8");
        std::fs::write(&small, "#EXTM3U\na.mp3\n").expect("write small");
        assert_eq!(
            read_m3u_file(&small).expect("small playlist"),
            b"#EXTM3U\na.mp3\n".to_vec()
        );
        // Huge paste: leading blank run does not eat the name cap.
        assert_eq!(
            clean_playlist_name(&format!("{}Road trip", " ".repeat(100_000))),
            "Road trip"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shortcuts_respect_focus_kind_and_modifiers() {
        use egui::Key;
        let plain = |key, focus| shortcut_action(key, false, false, false, false, focus);
        // Nothing focused: the full set works.
        assert_eq!(
            plain(Key::Space, FocusKind::None),
            Some(Shortcut::TogglePlay)
        );
        assert_eq!(
            plain(Key::ArrowRight, FocusKind::None),
            Some(Shortcut::SeekBy(5.0))
        );
        assert_eq!(
            plain(Key::ArrowUp, FocusKind::None),
            Some(Shortcut::VolumeBy(5))
        );
        assert_eq!(
            shortcut_action(Key::ArrowRight, true, false, false, false, FocusKind::None),
            Some(Shortcut::Next)
        );
        // A focused button/slider owns Space and arrows, but letter
        // shortcuts still reach playback (the old any-focus guard
        // killed every shortcut after any click).
        assert_eq!(plain(Key::Space, FocusKind::Widget), None);
        assert_eq!(plain(Key::ArrowRight, FocusKind::Widget), None);
        assert_eq!(plain(Key::K, FocusKind::Widget), Some(Shortcut::TogglePlay));
        assert_eq!(plain(Key::N, FocusKind::Widget), Some(Shortcut::Next));
        assert_eq!(plain(Key::P, FocusKind::Widget), Some(Shortcut::Previous));
        assert_eq!(plain(Key::M, FocusKind::Widget), Some(Shortcut::ToggleMute));
        assert_eq!(
            plain(Key::Q, FocusKind::Widget),
            Some(Shortcut::ToggleQueue)
        );
        assert_eq!(
            plain(Key::L, FocusKind::Widget),
            Some(Shortcut::SeekBy(10.0))
        );
        // Typing in a text field is never a shortcut.
        for key in [Key::Space, Key::K, Key::N, Key::M, Key::Q, Key::ArrowRight] {
            assert_eq!(plain(key, FocusKind::Text), None, "{key:?}");
        }
        // Alt combos and Ctrl+Space are not ours.
        assert_eq!(
            shortcut_action(Key::K, false, true, false, false, FocusKind::None),
            None
        );
        assert_eq!(
            shortcut_action(Key::Space, true, false, false, false, FocusKind::None),
            None
        );
        // Holding a toggle key must not strobe it; seek/volume repeat.
        let repeat = |key| shortcut_action(key, false, false, false, true, FocusKind::None);
        assert_eq!(repeat(Key::Space), None);
        assert_eq!(repeat(Key::K), None);
        assert_eq!(repeat(Key::M), None);
        assert_eq!(repeat(Key::ArrowRight), Some(Shortcut::SeekBy(5.0)));
        assert_eq!(repeat(Key::ArrowDown), Some(Shortcut::VolumeBy(-5)));
        assert_eq!(repeat(Key::L), Some(Shortcut::SeekBy(10.0)));
        // Ctrl/Cmd+F focuses search even with a widget focused,
        // but never while typing or on key repeat.
        assert_eq!(
            shortcut_action(Key::F, true, false, false, false, FocusKind::Widget),
            Some(Shortcut::FocusSearch)
        );
        assert_eq!(
            shortcut_action(Key::F, true, false, false, false, FocusKind::Text),
            None
        );
        assert_eq!(
            shortcut_action(Key::F, true, false, false, true, FocusKind::None),
            None
        );
        assert_eq!(plain(Key::F, FocusKind::None), None);
    }

    #[test]
    fn slider_keyboard_does_not_deadlock_inside_a_frame() {
        // Regression: slider_keyboard used to call
        // response.has_focus() inside ui.input(...). egui's Context
        // is a single RwLock and input() holds the write lock, so
        // has_focus (which re-enters ctx.input) self-deadlocked the
        // UI thread on the very first frame — the window never
        // appeared. This test completing at all is the assertion.
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let (_, response) =
                    ui.allocate_exact_size(egui::vec2(36.0, 104.0), egui::Sense::click_and_drag());
                assert_eq!(
                    slider_keyboard(ui, &response, true, -12.0..=12.0),
                    (0, None)
                );
                assert_eq!(
                    slider_keyboard(ui, &response, false, 0.0..=100.0),
                    (0, None)
                );
            });
        });
    }

    #[test]
    fn slider_home_end_reach_range_ends() {
        assert_eq!(slider_edge_value(true, false, &(-12.0..=12.0)), Some(-12.0));
        assert_eq!(slider_edge_value(false, true, &(-12.0..=12.0)), Some(12.0));
        assert_eq!(slider_edge_value(false, false, &(0.0..=200.0)), None);
        assert_eq!(slider_edge_value(true, true, &(0.0..=200.0)), Some(200.0));
    }

    #[test]
    fn eq_slider_mapping_round_trips() {
        let rail = egui::Rect::from_min_max(egui::pos2(0.0, 10.0), egui::pos2(6.0, 110.0));
        for gain in [-12.0f32, -3.0, 0.0, 5.0, 12.0] {
            let y = eq_gain_to_y(gain, rail);
            assert!((eq_y_to_gain(y, rail) - gain).abs() < 0.01, "gain {gain}");
        }
        // +12 at top, -12 at bottom, clamped outside.
        assert!(eq_gain_to_y(12.0, rail) < eq_gain_to_y(0.0, rail));
        assert_eq!(eq_gain_to_y(99.0, rail), eq_gain_to_y(12.0, rail));
    }

    #[test]
    fn side_column_and_fixed_widgets_fit_their_width() {
        // Full column at the default and screenshot widths, floor at
        // the minimum window width, never wider than the cap.
        assert_eq!(side_column_width(1320.0), 388.0);
        assert_eq!(side_column_width(1500.0), 388.0);
        assert_eq!(side_column_width(980.0), 332.0);
        assert!(side_column_width(1150.0) > 332.0);
        assert!(side_column_width(1150.0) < 388.0);
        // High zoom: effective width shrinks, column narrows with it
        // instead of starving the library (200% on 1320 -> 660).
        assert!(side_column_width(660.0) < 332.0);
        assert!(side_column_width(660.0) >= 272.0);
        assert_eq!(side_column_width(490.0), 272.0);
        // Fixed-size widgets shrink to their column instead of
        // expanding the panel past the window edge.
        assert_eq!(fit_width(96.0, 77.0), 77.0);
        assert_eq!(fit_width(34.0, 54.0), 34.0);
        assert_eq!(fit_width(124.0, -5.0), 0.0);
        // Add-dialog lists keep header/footer reachable: full cap
        // on a normal window, shrunk at high zoom (200% on 640 ->
        // 320 effective), never below a usable floor.
        assert_eq!(dialog_list_max_height(860.0, 190.0, 260.0), 260.0);
        assert_eq!(dialog_list_max_height(640.0, 190.0, 320.0), 320.0);
        assert_eq!(dialog_list_max_height(320.0, 190.0, 260.0), 130.0);
        assert_eq!(dialog_list_max_height(200.0, 190.0, 260.0), 80.0);
        // Narrow / high-zoom chrome: compact top bar and a footer
        // that yields its message before the attribution clips.
        assert!(top_bar_compact(490.0));
        assert!(top_bar_compact(759.0));
        assert!(!top_bar_compact(760.0));
        assert!(!top_bar_compact(1320.0));
        assert!(!footer_show_message(490.0));
        assert!(footer_show_message(560.0));
        assert!(footer_show_message(1320.0));
        // Short windows shrink the art so Sound Studio nears the
        // fold; normal windows keep the full disc.
        assert_eq!(now_playing_art_edge(356.0, 860.0), 168.0);
        assert_eq!(now_playing_art_edge(356.0, 640.0), 124.0);
        assert_eq!(now_playing_art_edge(240.0, 640.0), 124.0);
        assert!(now_playing_art_edge(180.0, 640.0) >= 104.0);
    }

    #[test]
    fn display_truncation_cuts_logical_end_not_persian_start() {
        // Long Persian name: the kept part is its logical beginning
        // (shaped), with the ellipsis at the logical end — not the
        // visual-order tail the old shape-then-truncate kept.
        let name = "لیست پخش آهنگ‌های محبوب من برای سفرهای طولانی";
        let shown = display_truncated(name, 12);
        assert_eq!(shown.as_ref(), i18n::shape(&truncate(name, 12)));
        assert_ne!(shown.as_ref(), truncate(&i18n::shape(name), 12).as_ref());
        // Latin that fits borrows; Latin that is cut ellipsizes.
        assert!(matches!(
            display_truncated("Samava", 30),
            std::borrow::Cow::Borrowed("Samava")
        ));
        assert_eq!(display_truncated("Samava offline player", 7), "Samava…");
    }

    #[test]
    fn new_playlist_default_name_is_logical_not_favorites() {
        // Blank name in any create path (incl. add-to-playlist
        // dialog) gets "Playlist N", never "Favorites"; the Persian
        // default stays in logical order for storage/search.
        assert_eq!(playlist_name_or_default("", "Playlist", 0), "Playlist 1");
        assert_eq!(playlist_name_or_default("   ", "Playlist", 4), "Playlist 5");
        assert_eq!(
            playlist_name_or_default("", i18n::FA.playlist_default, 1),
            format!("{} 2", i18n::FA.playlist_default)
        );
        assert!(!i18n::FA
            .playlist_default
            .chars()
            .any(|c| ('\u{fb50}'..='\u{feff}').contains(&c)));
        assert_eq!(
            playlist_name_or_default("  Road trip ", "Playlist", 0),
            "Road trip"
        );
    }

    #[test]
    fn sound_studio_effective_values_follow_manual_base_precedence() {
        // The readouts/markers display Params::effective_*; pin the
        // precedence they must keep: manual slider = base, Auto EQ adds
        // its per-song correction on top, full bypass when Auto EQ is off.
        let params = Params::default();
        params.set_bass(4.0);
        params.set_width(1.3);
        params.set_reverb(0.18);
        params.set_auto_bass(2.0);
        params.set_auto_width_factor(1.2);
        params.set_auto_reverb(0.10);
        // Auto EQ off: effective is exactly the manual base.
        assert_eq!(params.effective_bass(), 4.0);
        assert!((params.effective_width() - 1.3).abs() < 0.001);
        assert!((params.effective_reverb() - 0.18).abs() < 0.001);
        params.auto_enabled.store(true, Ordering::Relaxed);
        // Bass adds, Width multiplies, Reverb adds under the manual amount.
        assert_eq!(params.effective_bass(), 6.0);
        assert!((params.effective_width() - 1.56).abs() < 0.001);
        let reverb = params.effective_reverb();
        assert!(reverb > 0.18 && reverb < 0.28, "reverb {reverb}");
    }

    #[test]
    fn strength_names_map_to_factors() {
        assert_eq!(strength_factor("gentle"), analysis::STRENGTH_GENTLE);
        assert_eq!(strength_factor("balanced"), analysis::STRENGTH_BALANCED);
        assert_eq!(strength_factor("strong"), analysis::STRENGTH_STRONG);
        assert_eq!(strength_factor("bogus"), analysis::STRENGTH_BALANCED);
    }
    #[test]
    fn embedded_tags_override_filename() {
        // Fixture MP3 tagged Title=Snowman, Artist=Sia. Even if the file
        // were named "Snowman - Sia.mp3" (title first), tags must win.
        let dir = std::env::temp_dir().join("samava-tag-test");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("Snowman - Sia.mp3");
        std::fs::write(&path, include_bytes!("../tests/fixtures/tagged.mp3"))
            .expect("write fixture");
        let info = probe_track_info(&path);
        assert_eq!(info.title.as_deref(), Some("Snowman"));
        assert_eq!(info.artist.as_deref(), Some("Sia"));
        assert!(info.duration.unwrap_or(0.0) > 0.5);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn extinf_bare_title_applies_without_erasing_artist() {
        // Bare EXTINF title over a filename artist guess: the
        // specific title wins, the guessed artist survives.
        assert_eq!(
            apply_extinf_labels("Sia", "Snowman (Live)"),
            ("Sia".to_string(), "Snowman (Live)".to_string())
        );
        // "Artist - Title" EXTINF replaces both labels.
        assert_eq!(
            apply_extinf_labels("Sia", "Adele - Hello"),
            ("Adele".to_string(), "Hello".to_string())
        );
        // No filename artist guess: sentinel artist, EXTINF title.
        assert_eq!(
            apply_extinf_labels("Local audio", "Hello"),
            ("Local audio".to_string(), "Hello".to_string())
        );
    }

    #[test]
    fn m3u_parse_export_and_decode_hardening() {
        let base = Path::new("/music/lists");
        let parsed = parse_m3u(
            "\u{feff}#EXTM3U\n#EXTINF:123,Artist - Song\n../a b.mp3\n\
             #EXTINF:-1,\nhttps://example.com/stream.mp3\n\
             file:///music/My%20Song.flac\nsub\\win.mp3\n",
            base,
        );
        assert!(!parsed.truncated);
        let entries = parsed.entries;
        assert_eq!(entries.len(), 3, "{entries:?}");
        assert_eq!(entries[0].0, PathBuf::from("/music/a b.mp3"));
        assert_eq!(entries[0].1.as_deref(), Some("Artist - Song"));
        assert_eq!(entries[1].0, PathBuf::from("/music/My Song.flac"));
        #[cfg(not(windows))]
        assert_eq!(entries[2].0, PathBuf::from("/music/lists/sub/win.mp3"));
        // Export values cannot break the line-based format.
        assert_eq!(sanitize_m3u_field("a\nb\rc"), "a b c");
        assert_eq!(sanitize_export_name("a/b\\c:d"), "a_b_c_d");
        assert_eq!(sanitize_export_name("  ...  "), "Playlist");
        // UTF-16LE with BOM (Windows players) decodes.
        let mut bytes = vec![0xff, 0xfe];
        for unit in "#EXTM3U\n/song.mp3\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_playlist_bytes(&bytes), "#EXTM3U\n/song.mp3\n");
        // Persian user text is shaped for display; Latin is untouched.
        assert_ne!(display_text("سلام"), "سلام");
        assert_eq!(display_text("Samava"), "Samava");
        // Row text borrows when it fits / is Latin (no per-frame
        // allocation before egui's own copy); truncation is exact
        // at char boundaries, including the degenerate widths.
        assert!(matches!(
            display_text("Samava"),
            std::borrow::Cow::Borrowed("Samava")
        ));
        assert!(matches!(
            truncate("abc", 3),
            std::borrow::Cow::Borrowed("abc")
        ));
        assert_eq!(truncate("abcd", 3), "ab…");
        assert_eq!(truncate("abcd", 1), "…");
        assert_eq!(truncate("abcd", 0), "…");
        assert_eq!(truncate("", 0), "");
        assert_eq!(truncate("سلامx", 3), "سل…");
    }

    #[test]
    fn search_covers_filename_and_album_after_tags_win() {
        // Tags replaced the filename guess, but the file name and the
        // album must still find the track.
        let search = build_search_text(
            "Snowman",
            "Sia",
            "Everyday Is Christmas",
            Path::new("/music/01 sia-snowman-live.mp3"),
        );
        assert!(core::matches(&search, "snowman"));
        assert!(core::matches(&search, "christmas")); // album
        assert!(core::matches(&search, "live")); // filename only
        assert!(core::matches(&search, "01")); // filename only
        assert!(core::matches(&search, "sia snowman")); // artist-first order
        assert!(core::matches(&search, "christmas sia")); // album + artist
        assert!(!core::matches(&search, "jazz"));
        // Persian album/filename terms normalize like title/artist.
        let fa = build_search_text(
            "مرغ سحر",
            "شجریان",
            "آلبوم يك",
            Path::new("/music/مرغ-سحر.flac"),
        );
        assert!(core::matches(&fa, "یک")); // Persian ی/ک vs Arabic in album
    }

    #[test]
    fn library_sort_is_natural_with_deterministic_ties() {
        let make =
            |path: &str, title: &str, artist: &str, album: &str, size: u64, seq: u64| Track {
                path: SharedPath::from(path),
                title: shared_label(title.to_string()),
                artist: shared_label(artist.to_string()),
                album: album.into(),
                size,
                mtime_ns: UNKNOWN_MTIME_NS,
                duration: None,
                meta_flags: 0,
                search_text: Box::default(),
                added_seq: seq,
            };
        let tracks = vec![
            make("/m/10.mp3", "Track 10", "B", "", 100, 0),
            make("/m/2.mp3", "Track 2", "B", "", 100, 1),
            make("/m/same-b.mp3", "Same", "Beta", "Zoo", 50, 2),
            make("/m/same-a.mp3", "Same", "Alpha", "Zoo", 50, 3),
            make("/m/1.mp3", "Track 1", "B", "", 300, 4),
        ];
        let order = |mode: SortMode| -> Vec<String> {
            let mut indices: Vec<usize> = (0..tracks.len()).collect();
            sort_track_indices(&tracks, &mut indices, mode);
            indices
                .iter()
                .map(|&i| tracks[i].path.to_string_lossy().into_owned())
                .collect()
        };
        // Natural numbers; identical titles tie-break by artist.
        assert_eq!(
            order(SortMode::Title),
            vec![
                "/m/same-a.mp3",
                "/m/same-b.mp3",
                "/m/1.mp3",
                "/m/2.mp3",
                "/m/10.mp3"
            ]
        );
        // Artist, then album, then natural title.
        assert_eq!(
            order(SortMode::Artist),
            vec![
                "/m/same-a.mp3",
                "/m/1.mp3",
                "/m/2.mp3",
                "/m/10.mp3",
                "/m/same-b.mp3"
            ]
        );
        // Size descending; equal sizes tie-break by title/artist,
        // not by walk order (Track 2 was imported after Track 10).
        assert_eq!(
            order(SortMode::Size),
            vec![
                "/m/1.mp3",
                "/m/2.mp3",
                "/m/10.mp3",
                "/m/same-a.mp3",
                "/m/same-b.mp3"
            ]
        );
        assert_eq!(
            order(SortMode::RecentlyAdded),
            vec![
                "/m/1.mp3",
                "/m/same-a.mp3",
                "/m/same-b.mp3",
                "/m/2.mp3",
                "/m/10.mp3"
            ]
        );
    }

    #[test]
    fn metadata_tags_join_multi_artist_and_skip_invisible_labels() {
        use symphonia::core::meta::{MetadataBuilder, StandardTagKey, Tag, Value};
        let tag = |key: StandardTagKey, value: &str| Tag {
            std_key: Some(key),
            key: String::new(),
            value: Value::String(value.to_string()),
        };
        let mut builder = MetadataBuilder::new();
        builder.add_tag(tag(StandardTagKey::Artist, "Sia"));
        builder.add_tag(tag(StandardTagKey::Artist, "David Guetta"));
        builder.add_tag(tag(StandardTagKey::Artist, "Sia")); // duplicate value
        builder.add_tag(tag(StandardTagKey::TrackTitle, "\u{200c}\u{feff}"));
        builder.add_tag(tag(
            StandardTagKey::Album,
            &format!("{}Real Album", " ".repeat(400)),
        ));
        let revision = builder.metadata();
        let mut info = TrackInfo::default();
        read_metadata_tags(&mut info, &revision);
        assert_eq!(info.artist.as_deref(), Some("Sia, David Guetta"));
        // Invisible-only title is no title (filename fallback stays).
        assert_eq!(info.title, None);
        // Leading padding must not eat the 300-char cap.
        assert_eq!(info.album.as_deref(), Some("Real Album"));
        // A second revision's artist is the same tag seen again,
        // not another duet partner: it must not append.
        let mut builder = MetadataBuilder::new();
        builder.add_tag(tag(StandardTagKey::Artist, "Someone Else"));
        builder.add_tag(tag(StandardTagKey::TrackTitle, "Real Title"));
        read_metadata_tags(&mut info, &builder.metadata());
        assert_eq!(info.artist.as_deref(), Some("Sia, David Guetta"));
        assert_eq!(info.title.as_deref(), Some("Real Title"));
    }

    #[test]
    fn playlist_name_updates_only_sync_tag_sourced_fields() {
        let mut list = playlist("p1");
        list.tracks = vec![SavedTrack {
            path: SharedPath::from("/m/a.mp3"),
            title: Arc::from("EXTINF Title"),
            artist: Arc::from("EXTINF Artist"),
        }];
        let mut playlists = vec![list];
        // Title tag probed, no artist tag: the saved artist (from
        // EXTINF) must survive; only the title syncs.
        let mut updates: PlaylistNameUpdates = HashMap::new();
        updates.insert(
            SharedPath::from("/m/a.mp3"),
            (Some(Arc::from("Tag Title")), None),
        );
        apply_playlist_name_updates(&mut playlists, &updates);
        assert_eq!(&*playlists[0].tracks[0].title, "Tag Title");
        assert_eq!(&*playlists[0].tracks[0].artist, "EXTINF Artist");
    }

    #[test]
    fn folder_walk_skips_hidden_below_root_but_not_the_root() {
        let dir = std::env::temp_dir().join(format!("samava-hidden-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".Trash-1000")).expect("trash dir");
        std::fs::create_dir_all(dir.join("album")).expect("album dir");
        std::fs::write(dir.join("album/song.mp3"), b"x").expect("song");
        std::fs::write(dir.join(".Trash-1000/deleted.mp3"), b"x").expect("trashed");
        std::fs::write(dir.join("._song.mp3"), b"x").expect("appledouble");
        std::fs::write(dir.join(".hidden.mp3"), b"x").expect("hidden");
        // A hidden name that is not valid UTF-8 prunes too, where
        // the filesystem allows creating one (Linux yes; macOS
        // APFS rejects non-UTF-8 names with EILSEQ, so creation
        // failure there just skips this sub-case).
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::OsStr::from_bytes(b".\xffhidden.mp3");
            let _ = std::fs::write(dir.join(name), b"x");
        }
        let found: Vec<String> = walk_import_dir(&dir)
            .filter(|e| e.file_type().is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(found, vec!["song.mp3"]);
        // A hidden folder picked explicitly is the root: it walks.
        let found: Vec<String> = walk_import_dir(&dir.join(".Trash-1000"))
            .filter(|e| e.file_type().is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(found, vec!["deleted.mp3"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m3u_import_rejects_schemes_and_bounds_input() {
        let base = Path::new("/music/lists");
        let parsed = parse_m3u(
            "#EXTM3U\n\
             ftp://example.com/a.mp3\n\
             smb://server/share/a.mp3\n\
             data:audio/mpeg;base64,AAAA\n\
             spotify:track:123\n\
             javascript:alert(1)\n\
             file://evilhost/music/a.mp3\n\
             \\\\evilhost\\share\\a.mp3\n\
             //evilhost/share/a.mp3\n\
             file:///%5C%5Cevilhost%5Cshare%5Ca.mp3\n\
             file:/music/local.mp3\n\
             file://localhost/music/local2.mp3\n\
             relative.mp3\n",
            base,
        );
        let paths: Vec<PathBuf> = parsed.entries.iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/music/local.mp3"),
                PathBuf::from("/music/local2.mp3"),
                PathBuf::from("/music/lists/relative.mp3"),
            ]
        );
        // LOCALHOST is still local; a colon+space relative name is a
        // file, not a scheme.
        let parsed = parse_m3u("file://LOCALHOST/music/local3.mp3\nLive: Song.mp3\n", base);
        let paths: Vec<PathBuf> = parsed.entries.iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/music/local3.mp3"),
                PathBuf::from("/music/lists/Live: Song.mp3"),
            ]
        );
        // file: URI query/fragment is URL syntax, not the file name;
        // a percent-encoded '#' stays part of it. A plain entry
        // literally named "%2e%2e" is a file, not a ".." directory.
        let parsed = parse_m3u(
            "file:///music/song.mp3#t=30\n\
             file:///music/other.mp3?dl=1\n\
             file:///music/a%23b.mp3\n\
             %2e%2e\n",
            base,
        );
        let paths: Vec<PathBuf> = parsed.entries.iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/music/song.mp3"),
                PathBuf::from("/music/other.mp3"),
                PathBuf::from("/music/a#b.mp3"),
                PathBuf::from("/music/lists/%2e%2e"),
            ]
        );
        // Drive letters and colon-bearing filenames are paths, not schemes.
        assert_eq!(m3u_scheme("C:\\music\\a.mp3"), None);
        assert_eq!(m3u_scheme("https://example.com/a.mp3"), Some("https"));
        assert_eq!(m3u_scheme("12:30 song.mp3"), None);
        // Oversized lines are skipped; EXTINF titles are capped.
        let long_line = format!("/{}.mp3", "x".repeat(MAX_M3U_LINE_BYTES));
        let long_title = "t".repeat(1000);
        let parsed = parse_m3u(
            &format!("#EXTINF:10,{long_title}\nok.mp3\n{long_line}\n"),
            base,
        );
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(
            parsed.entries[0].1.as_deref().map(|t| t.chars().count()),
            Some(MAX_M3U_TITLE_CHARS)
        );
        // Entry cap truncates instead of growing without bound.
        let many = (0..MAX_M3U_ENTRIES + 5)
            .map(|i| format!("song{i}.mp3"))
            .collect::<Vec<_>>()
            .join("\n");
        let parsed = parse_m3u(&many, base);
        assert_eq!(parsed.entries.len(), MAX_M3U_ENTRIES);
        assert!(parsed.truncated);
    }

    #[test]
    fn m3u_export_writes_real_durations() {
        let mut list = playlist("p1");
        list.tracks = vec![
            SavedTrack {
                path: SharedPath::from("/m/a.mp3"),
                title: Arc::from("Song\nInjected"),
                artist: Arc::from("Artist"),
            },
            SavedTrack {
                path: SharedPath::from("/m/b.mp3"),
                title: Arc::from("Unknown length"),
                artist: Arc::from("Artist"),
            },
            SavedTrack {
                path: SharedPath::from("/m/c.mp3"),
                title: Arc::from("Broken"),
                artist: Arc::from("Artist"),
            },
        ];
        let text = format_m3u_export(&list, &|path| match path.to_str() {
            Some("/m/a.mp3") => Some(123.6),
            Some("/m/c.mp3") => Some(f64::NAN),
            _ => None,
        });
        assert!(text.starts_with("\u{feff}#EXTM3U\n#EXTINF:124,Artist - Song Injected\n/m/a.mp3\n"));
        assert!(text.contains("#EXTINF:-1,Artist - Unknown length\n/m/b.mp3\n"));
        assert!(text.contains("#EXTINF:-1,Artist - Broken\n/m/c.mp3\n"));
        // Round trip: exported durations/titles parse back.
        let parsed = parse_m3u(&text, Path::new("/"));
        assert_eq!(parsed.entries.len(), 3);
        assert_eq!(parsed.entries[0].0, PathBuf::from("/m/a.mp3"));
        // A trailing space in the file name is part of the path
        // line, not padding to trim away on export.
        let mut spaced = playlist("p2");
        spaced.tracks = vec![SavedTrack {
            path: SharedPath::from("/m/d.mp3 "),
            title: Arc::from("Spaced"),
            artist: Arc::from("Artist"),
        }];
        let text = format_m3u_export(&spaced, &|_| None);
        assert!(text.contains("\n/m/d.mp3 \n"), "{text:?}");
    }

    #[test]
    fn restored_queue_keeps_full_context_and_exact_copy() {
        let context = RestoreContext {
            queue: vec![
                SharedPath::from("/m/a.mp3"),
                SharedPath::from("/m/b.mp3"),
                SharedPath::from("/m/gone.mp3"),
                SharedPath::from("/m/b.mp3"),
            ],
            base: vec![
                SharedPath::from("/m/b.mp3"),
                SharedPath::from("/m/a.mp3"),
                SharedPath::from("/m/gone.mp3"),
            ],
            pos: 3,
        };
        let exists = |path: &SharedPath| path.as_path() != Path::new("/m/gone.mp3");
        let last = SharedPath::from("/m/b.mp3");
        let (queue, base, pos) = restore_queue_context(&context, &last, &exists).expect("context");
        // Missing entry dropped, duplicate kept, exact copy selected.
        assert_eq!(
            queue,
            vec![
                SharedPath::from("/m/a.mp3"),
                SharedPath::from("/m/b.mp3"),
                SharedPath::from("/m/b.mp3")
            ]
        );
        assert_eq!(pos, 2);
        assert_eq!(
            base,
            vec![SharedPath::from("/m/b.mp3"), SharedPath::from("/m/a.mp3")]
        );
        // No persisted context / last track gone: caller derives one.
        assert!(restore_queue_context(&RestoreContext::default(), &last, &exists).is_none());
        assert!(
            restore_queue_context(&context, &SharedPath::from("/m/gone.mp3"), &exists).is_none()
        );
    }

    #[test]
    fn playlist_rename_trims_caps_and_rejects_empty() {
        let mut playlists = vec![playlist("a"), playlist("b")];
        assert!(apply_playlist_rename(&mut playlists, "a", "  Road trip  "));
        assert_eq!(playlists[0].name, "Road trip");
        assert!(!apply_playlist_rename(&mut playlists, "a", "Road trip"));
        assert!(!apply_playlist_rename(&mut playlists, "a", "   "));
        assert_eq!(playlists[0].name, "Road trip");
        assert!(!apply_playlist_rename(&mut playlists, "gone", "Nope"));
        let long = "x".repeat(200);
        assert!(apply_playlist_rename(&mut playlists, "b", &long));
        assert_eq!(playlists[1].name.chars().count(), 80);
        // Pasted newlines/tabs (incl. Persian names) become spaces,
        // and the 80-char cap leaves no trailing space.
        assert_eq!(clean_playlist_name("لیست\nمن\t"), "لیست من");
        assert_eq!(
            clean_playlist_name(&format!("{} y", "x".repeat(79))).len(),
            79
        );
        // Export names: Windows-reserved and trailing dot/space.
        assert_eq!(sanitize_export_name("CON"), "_CON");
        assert_eq!(sanitize_export_name("com0"), "_com0");
        assert_eq!(sanitize_export_name("LPT0.txt"), "_LPT0.txt");
        assert_eq!(sanitize_export_name("CONIN$"), "_CONIN$");
        assert_eq!(sanitize_export_name("conout$.m3u8"), "_conout$.m3u8");
        // Lowercase #extinf still carries its title; a NUL-corrupt
        // entry consumes its title instead of passing it on.
        let parsed = parse_m3u(
            "#extinf:10,Artist - Song\na.mp3\n#EXTINF:10,Ghost - Title\nbad\0line.mp3\nb.mp3\n",
            Path::new("/music/lists"),
        );
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.entries[0].1.as_deref(), Some("Artist - Song"));
        assert_eq!(parsed.entries[1].1, None);
        assert_eq!(sanitize_export_name("aux.mp3"), "_aux.mp3");
        // Superscript reserved spellings are prefixed too, and a
        // long multi-byte name stays within filename byte limits.
        assert_eq!(sanitize_export_name("COM\u{b9}"), "_COM\u{b9}");
        assert_eq!(sanitize_export_name("lpt\u{b2}.txt"), "_lpt\u{b2}.txt");
        let emoji_name = sanitize_export_name(&"\u{1f3b5}".repeat(80));
        assert!(emoji_name.len() <= 240, "{} bytes", emoji_name.len());
        assert!(!emoji_name.is_empty());
        // Lone-CR (old-Mac) playlists parse like LF/CRLF ones.
        let parsed = parse_m3u(
            "#EXTM3U\r#EXTINF:10,Artist - Song\rone.mp3\rtwo.flac\r",
            Path::new("/music/lists"),
        );
        let paths: Vec<PathBuf> = parsed.entries.iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/music/lists/one.mp3"),
                PathBuf::from("/music/lists/two.flac"),
            ]
        );
        assert_eq!(parsed.entries[0].1.as_deref(), Some("Artist - Song"));
        // Folder-scan extensions cover the MPEG/MP4 audio spellings.
        for name in ["a.mpa", "a.m4r", "a.3ga", "a.MP3"] {
            assert!(is_audio_path(Path::new(name)), "{name}");
        }
        assert!(!is_audio_path(Path::new("a.opus")));
        assert_eq!(sanitize_export_name("Road trip..."), "Road trip");
        assert_eq!(sanitize_export_name("..."), "Playlist");
        // M3U directory entries never become tracks.
        let parsed = parse_m3u(
            ".\n..\nsub/..\n/music/.\nfile:///music/%2E%2E\nok.mp3\n",
            Path::new("/music/lists"),
        );
        let paths: Vec<PathBuf> = parsed.entries.iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(paths, vec![PathBuf::from("/music/lists/ok.mp3")]);
    }

    #[test]
    fn track_index_map_tracks_positions() {
        let make = |path: &str| Track {
            path: SharedPath::from(path),
            title: Arc::from(path),
            artist: shared_path::empty_label(),
            album: Box::default(),
            size: 0,
            mtime_ns: UNKNOWN_MTIME_NS,
            duration: None,
            meta_flags: 0,
            search_text: Box::default(),
            added_seq: 0,
        };
        let mut tracks = vec![make("/m/a.mp3"), make("/m/b.mp3"), make("/m/c.mp3")];
        let index = index_tracks(&tracks);
        assert_eq!(index.get(&SharedPath::from("/m/b.mp3")), Some(&1));
        // Index keys are the tracks' own allocations, not copies.
        assert!(index
            .keys()
            .all(|key| tracks.iter().any(|t| t.path.ptr_eq(key))));
        tracks.remove(0);
        let index = index_tracks(&tracks);
        assert_eq!(index.get(&SharedPath::from("/m/b.mp3")), Some(&0));
        assert_eq!(index.get(&SharedPath::from("/m/a.mp3")), None);
    }

    #[test]
    fn cover_request_queue_is_bounded_and_pending_never_leaks() {
        // Full queue: request is refused and NOT marked pending,
        // so a later frame can retry it (rapid skipping must not
        // pile stale requests ahead of the on-screen track, nor
        // leak pending entries no result will ever clear).
        let (tx, rx) = sync_channel::<SharedPath>(1);
        let mut pending: HashSet<SharedPath> = HashSet::new();
        let a = SharedPath::from("/m/a.mp3");
        let b = SharedPath::from("/m/b.mp3");
        assert!(queue_cover_request(&tx, &mut pending, &a));
        assert!(pending.contains(&a));
        // Already in flight: no duplicate queue entry.
        assert!(!queue_cover_request(&tx, &mut pending, &a));
        // Queue full: b refused, not pending.
        assert!(!queue_cover_request(&tx, &mut pending, &b));
        assert!(!pending.contains(&b));
        // Worker drains one; b now queues.
        assert_eq!(rx.try_recv().ok(), Some(a.clone()));
        pending.remove(&a);
        assert!(queue_cover_request(&tx, &mut pending, &b));
        assert!(pending.contains(&b));
        // Dead worker: refused, not pending.
        drop(rx);
        let c = SharedPath::from("/m/c.mp3");
        assert!(!queue_cover_request(&tx, &mut pending, &c));
        assert!(!pending.contains(&c));
    }

    #[test]
    fn cover_worker_wakes_ui_when_result_lands() {
        // The idle/paused window no longer polls for cover results:
        // the worker itself must wake it, exactly once per result.
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = wakes.clone();
        let (tx, rx) = spawn_cover_worker(Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        }));
        tx.send(SharedPath::from("/definitely/missing/song.mp3"))
            .expect("send cover request");
        let (_path, image) = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("cover result");
        assert!(image.is_none());
        // Wake fires after the send; allow the worker a moment.
        let deadline = Instant::now() + Duration::from_secs(5);
        while wakes.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn async_import_worker_walks_folders_off_thread() {
        let dir = std::env::temp_dir().join(format!("samava-import-test-{}", std::process::id()));
        let nested = dir.join("nested");
        std::fs::create_dir_all(&nested).expect("temp dirs");
        std::fs::write(dir.join("a.mp3"), b"x").expect("a");
        std::fs::write(nested.join("b.flac"), b"x").expect("b");
        std::fs::write(nested.join("notes.txt"), b"x").expect("notes");
        std::fs::write(dir.join("explicit.xyz"), b"x").expect("explicit");
        let (tx, rx) = spawn_import_worker(Arc::new(AtomicU64::new(0)));
        tx.send(ImportJob {
            id: 7,
            generation: 0,
            paths: vec![
                SharedPath::from_path_buf(dir.clone()),
                SharedPath::from_path_buf(dir.join("explicit.xyz")),
                SharedPath::from_path_buf(dir.join("missing.mp3")),
            ],
        })
        .expect("send job");
        let mut found: Vec<SharedPath> = Vec::new();
        loop {
            match rx
                .recv_timeout(Duration::from_secs(10))
                .expect("import event")
            {
                ImportEvent::Batch { id, tracks } => {
                    assert_eq!(id, 7);
                    found.extend(tracks.into_iter().map(|t| t.path));
                }
                ImportEvent::Done { id, saw_any } => {
                    assert_eq!(id, 7);
                    assert!(saw_any);
                    break;
                }
            }
        }
        found.sort_by_cached_key(|p| p.to_string_lossy().into_owned());
        // Folder: audio extensions only, recursive. Explicit file:
        // attempted despite unknown extension. Missing: skipped.
        assert_eq!(
            found,
            vec![
                SharedPath::from_path_buf(dir.join("a.mp3")),
                SharedPath::from_path_buf(dir.join("explicit.xyz")),
                SharedPath::from_path_buf(nested.join("b.flac")),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn folder_import_includes_symlinks_and_cancelled_job_stops() {
        let dir = std::env::temp_dir().join(format!("samava-link-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("real.mp3"), b"x").expect("real");
        std::os::unix::fs::symlink(dir.join("real.mp3"), dir.join("link.mp3")).expect("link");
        std::os::unix::fs::symlink(dir.join("missing.mp3"), dir.join("broken.mp3"))
            .expect("broken link");
        let generation = Arc::new(AtomicU64::new(1));
        let (tx, rx) = spawn_import_worker(generation);
        // Stale generation (Clear Library already happened): the
        // worker must not walk it at all.
        tx.send(ImportJob {
            id: 1,
            generation: 0,
            paths: vec![SharedPath::from_path_buf(dir.clone())],
        })
        .expect("cancelled job");
        tx.send(ImportJob {
            id: 2,
            generation: 1,
            paths: vec![SharedPath::from_path_buf(dir.clone())],
        })
        .expect("live job");
        let mut found: Vec<SharedPath> = Vec::new();
        let mut done = 0;
        while done < 2 {
            match rx.recv_timeout(Duration::from_secs(10)).expect("event") {
                ImportEvent::Batch { id, tracks } => {
                    assert_eq!(id, 2, "cancelled job produced a batch");
                    found.extend(tracks.into_iter().map(|t| t.path));
                }
                ImportEvent::Done { .. } => done += 1,
            }
        }
        found.sort_by_cached_key(|p| p.to_string_lossy().into_owned());
        assert_eq!(
            found,
            vec![
                SharedPath::from_path_buf(dir.join("link.mp3")),
                SharedPath::from_path_buf(dir.join("real.mp3")),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_hit_avoids_probe_and_mismatch_reprobes() {
        let prepared = || PreparedTrack {
            path: SharedPath::from("/m/Artist - Guess.mp3"),
            title: shared_label("Guess".to_string()),
            artist: shared_label("Artist".to_string()),
            size: 8_000_000,
            mtime_ns: Some(1_700_000_000_123_456_789),
            search_text: build_search_text(
                "Guess",
                "Artist",
                "",
                Path::new("/m/Artist - Guess.mp3"),
            ),
        };
        let entry = storage::TrackCacheEntry {
            path: SharedPath::from("/m/Artist - Guess.mp3"),
            size: 8_000_000,
            mtime_ns: 1_700_000_000_123_456_789,
            duration_ms: Some(213_456),
            title: Some(Arc::from("Real Title")),
            artist: Some(Arc::from("Real Artist")),
            album: Some(Box::from("Real Album")),
        };
        // Validated hit: no probe queued, cached metadata applied,
        // search covers the album exactly as after a fresh probe.
        let (track, needs_probe) = track_from_prepared(prepared(), Some(entry.clone()), 1);
        assert!(!needs_probe);
        assert!(track.probed() && track.title_from_tag() && track.artist_from_tag());
        assert_eq!(&*track.title, "Real Title");
        assert_eq!(&*track.artist, "Real Artist");
        assert_eq!(&*track.album, "Real Album");
        assert_eq!(track.duration, Some(213.456));
        assert!(core::matches(&track.search_text, "real album"));
        // Negative hit (probed, no tags/duration): still no probe,
        // filename guess stays.
        let negative = storage::TrackCacheEntry {
            duration_ms: None,
            title: None,
            artist: None,
            album: None,
            ..entry.clone()
        };
        let (track, needs_probe) = track_from_prepared(prepared(), Some(negative), 2);
        assert!(!needs_probe);
        assert!(track.probed() && !track.title_from_tag() && !track.artist_from_tag());
        assert_eq!(&*track.title, "Guess");
        assert_eq!(track.duration, None);
        // File changed since probing (size or mtime): stale entry
        // discarded, probe queued, guess labels until it lands.
        for stale in [
            storage::TrackCacheEntry {
                size: 8_000_001,
                ..entry.clone()
            },
            storage::TrackCacheEntry {
                mtime_ns: entry.mtime_ns + 1,
                ..entry.clone()
            },
        ] {
            let (track, needs_probe) = track_from_prepared(prepared(), Some(stale), 3);
            assert!(needs_probe);
            assert!(!track.probed());
            assert_eq!(&*track.title, "Guess");
            assert_eq!(track.duration, None);
        }
        // No entry at all: probe as before.
        let (_, needs_probe) = track_from_prepared(prepared(), None, 4);
        assert!(needs_probe);
    }

    #[test]
    fn track_cache_snapshot_only_probed_with_fingerprint() {
        let make = |path: &str, probed: bool, mtime_ns: Option<i64>| Track {
            path: SharedPath::from(path),
            title: shared_label("Title".to_string()),
            artist: shared_label("Artist".to_string()),
            album: Box::default(),
            size: 100,
            mtime_ns: mtime_ns.unwrap_or(UNKNOWN_MTIME_NS),
            duration: Some(61.2345),
            meta_flags: if probed { META_PROBED } else { 0 } | META_TITLE_FROM_TAG,
            search_text: Box::default(),
            added_seq: 0,
        };
        let tracks = vec![
            make("/m/probed.mp3", true, Some(42)),
            make("/m/guess.mp3", false, Some(42)),
            make("/m/no-mtime.mp3", true, None),
        ];
        let mut leftover: HashMap<SharedPath, storage::TrackCacheEntry> = HashMap::new();
        leftover.insert(
            SharedPath::from("/m/elsewhere.mp3"),
            storage::TrackCacheEntry {
                path: SharedPath::from("/m/elsewhere.mp3"),
                size: 7,
                mtime_ns: 9,
                ..storage::TrackCacheEntry::default()
            },
        );
        let snapshot = track_cache_snapshot(&tracks, &leftover);
        assert_eq!(snapshot.len(), 2, "{snapshot:?}");
        // Library tracks first (cap priority), leftover appended.
        assert_eq!(snapshot[0].path, "/m/probed.mp3");
        assert_eq!(snapshot[0].duration_ms, Some(61_235));
        assert_eq!(snapshot[0].album, None);
        // Tag title cached; filename-guess artist is not.
        assert!(snapshot[0].title.is_some());
        assert_eq!(snapshot[0].artist, None);
        assert_eq!(snapshot[1].path, "/m/elsewhere.mp3");
    }

    #[test]
    fn prepare_track_reports_cache_fingerprint() {
        let dir =
            std::env::temp_dir().join(format!("samava-fingerprint-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("song.mp3");
        std::fs::write(&path, b"12345678").expect("write");
        let prepared = prepare_track(SharedPath::from_path_buf(path.clone())).expect("prepared");
        assert_eq!(prepared.size, 8);
        let mtime_ns = prepared.mtime_ns.expect("mtime on this filesystem");
        let entry = storage::TrackCacheEntry {
            path: prepared.path.clone(),
            size: prepared.size,
            mtime_ns,
            ..storage::TrackCacheEntry::default()
        };
        assert!(entry.matches(prepared.size, prepared.mtime_ns));
        // Rewriting the file changes the fingerprint, so the cached
        // metadata can no longer be trusted for it.
        std::fs::write(&path, b"123456789").expect("rewrite");
        let reprepared = prepare_track(SharedPath::from_path_buf(path)).expect("prepared");
        assert!(!entry.matches(reprepared.size, reprepared.mtime_ns));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_audio_file_probes_to_empty_info() {
        let dir = std::env::temp_dir().join("samava-corrupt-test");
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("broken.mp3");
        std::fs::write(&path, b"not audio at all, just text").expect("write");
        let info = probe_track_info(&path);
        assert!(info.duration.is_none());
        assert!(info.title.is_none() && info.artist.is_none());
        let missing = probe_track_info(&dir.join("does-not-exist.flac"));
        assert!(missing.duration.is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_counts_stat_each_path_once_but_count_per_playlist() {
        // The same library in two playlists: one stat per distinct
        // path, but the missing track still counts in both rows.
        let stats = std::cell::Cell::new(0usize);
        let job: MissingJob = vec![
            (
                "a".to_string(),
                vec![
                    SharedPath::from("/m/kept.mp3"),
                    SharedPath::from("/m/gone.mp3"),
                    SharedPath::from("/m/gone.mp3"),
                ],
            ),
            (
                "b".to_string(),
                vec![
                    SharedPath::from("/m/gone.mp3"),
                    SharedPath::from("/m/kept.mp3"),
                ],
            ),
        ];
        let counts = count_missing_with(&job, &|path| {
            stats.set(stats.get() + 1);
            path.as_os_str() == "/m/kept.mp3"
        });
        assert_eq!(stats.get(), 2, "distinct paths stat-ed once");
        assert_eq!(
            counts,
            vec![("a".to_string(), 3, 2), ("b".to_string(), 2, 1),]
        );
    }

    #[test]
    fn missing_worker_wakes_ui_when_counts_land() {
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = wakes.clone();
        let (tx, rx) = spawn_missing_worker(Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        }));
        tx.send(vec![(
            "p".to_string(),
            vec![SharedPath::from("/definitely/missing/song.mp3")],
        )])
        .expect("send missing job");
        let counts = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("missing counts");
        assert_eq!(counts, vec![("p".to_string(), 1, 1)]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while wakes.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(wakes.load(Ordering::Relaxed) >= 1, "worker wakes the UI");
    }

    /// Pass-15 large-library timings: one full filter/sort rebuild
    /// (the cost paid per import/probe batch and per search keystroke
    /// at 10k tracks) and one missing-file sweep over two playlists
    /// that both contain the whole library (the old UI-thread stat
    /// sweep, duplicates included). Ignored; run explicitly:
    /// `cargo test --release main_tests::measure_10k_sort_and_missing -- --ignored --exact --nocapture`
    #[test]
    #[ignore = "timing measurement; run explicitly"]
    fn measure_10k_sort_and_missing() {
        const N: usize = 10_000;
        let mut tracks: Vec<Track> = Vec::with_capacity(N);
        for i in 0..N {
            let artist = format!("Artist {:03}", i / 50);
            let title = format!("Song Title Number {i}");
            let album = format!("Album {:02}", (i / 10) % 40);
            let path = SharedPath::from(format!("/nonexistent/{artist}/{album}/{title}.mp3"));
            let search_text = build_search_text(&title, &artist, &album, &path);
            tracks.push(Track {
                path,
                title: shared_label(title),
                artist: shared_label(artist),
                album: album.into_boxed_str(),
                size: 8_000_000,
                mtime_ns: UNKNOWN_MTIME_NS,
                duration: Some(213.0),
                meta_flags: META_PROBED,
                search_text,
                added_seq: i as u64,
            });
        }
        // Deterministic non-sorted order so the sort does real work.
        tracks.reverse();
        let mut best_sort = Duration::MAX;
        for _ in 0..5 {
            let mut indices: Vec<usize> = (0..N).collect();
            let started = Instant::now();
            sort_track_indices(&tracks, &mut indices, SortMode::Title);
            best_sort = best_sort.min(started.elapsed());
            std::hint::black_box(&indices);
        }
        let job: Vec<(String, Vec<SharedPath>)> = (0..2)
            .map(|p| {
                (
                    format!("p{p}"),
                    tracks.iter().map(|t| t.path.clone()).collect(),
                )
            })
            .collect();
        let started = Instant::now();
        let counts = count_missing(&job);
        let sweep = started.elapsed();
        eprintln!(
            "10k: title sort rebuild best {best_sort:?}; missing sweep 2x10k (deduped) {sweep:?} -> {counts:?}"
        );
        assert_eq!(counts.len(), 2);
        assert!(counts
            .iter()
            .all(|(_, total, missing)| *total == N && *missing == N));
    }

    /// 10k-track library RAM measurement (live requested heap bytes
    /// via the counting allocator). Scenario: a restored, probed
    /// library playing from the full list — tracks + path index +
    /// queue + queue base + favorites (every 5th track) + one
    /// playlist containing every track + the filtered index list,
    /// all shrink-to-fit as the app leaves them after an import.
    /// Measured 2026-12-13 (avg path 70 B): 9,077,338 live heap
    /// bytes before path/label interning (907.7 B/track), 4,767,050
    /// after (476.7 B/track, -47%). Pass 9A's probe-cache
    /// fingerprint + metadata flags add 16 B/track (Track 128 B):
    /// 4,927,050 measured. The budget below guards the win.
    /// Ignored in the normal suite (parallel tests would pollute the
    /// counter); run explicitly, single-threaded:
    /// `cargo test --release main_tests::measure_10k_library_ram -- --ignored --exact --test-threads=1 --nocapture`
    #[test]
    #[ignore = "RAM measurement; run explicitly single-threaded"]
    fn measure_10k_library_ram() {
        use std::sync::atomic::Ordering;
        const N: usize = 10_000;
        // Warm lazy statics so they land outside the measured window.
        let warm: Vec<String> = (0..16).map(|i| format!("warm {i}")).collect();
        std::hint::black_box(&warm);
        drop(warm);
        let before = test_alloc::LIVE_BYTES.load(Ordering::Relaxed);

        let mut tracks: Vec<Track> = Vec::with_capacity(N);
        for i in 0..N {
            let artist = format!("Artist {:03}", i / 50);
            let title = format!("Song Title Number {i}");
            let album = format!("Album {:02}", (i / 10) % 40);
            let path = SharedPath::from(format!(
                "/home/samyar/Music/{artist}/{album}/{:02} - {title}.mp3",
                (i % 10) + 1
            ));
            let search_text = build_search_text(&title, &artist, &album, &path);
            tracks.push(Track {
                path,
                title: shared_label(title),
                artist: shared_label(artist),
                album: album.into_boxed_str(),
                size: 8_000_000,
                mtime_ns: 1_700_000_000_000_000_000,
                duration: Some(213.0),
                meta_flags: META_PROBED | META_TITLE_FROM_TAG | META_ARTIST_FROM_TAG,
                search_text,
                added_seq: i as u64,
            });
        }
        tracks.shrink_to_fit();
        let mut track_index = index_tracks(&tracks);
        track_index.shrink_to_fit();
        let queue: Vec<SharedPath> = tracks.iter().map(|t| t.path.clone()).collect();
        let queue_base: Vec<SharedPath> = tracks.iter().map(|t| t.path.clone()).collect();
        let mut favorites: HashSet<SharedPath> =
            tracks.iter().step_by(5).map(|t| t.path.clone()).collect();
        favorites.shrink_to_fit();
        let mut playlist = playlist("all");
        playlist.tracks = tracks
            .iter()
            .map(|t| SavedTrack {
                path: t.path.clone(),
                title: t.title.clone(),
                artist: t.artist.clone(),
            })
            .collect();
        playlist.tracks.shrink_to_fit();
        let filtered: Vec<usize> = (0..N).collect();

        let live = test_alloc::LIVE_BYTES.load(Ordering::Relaxed) - before;
        let avg_path = tracks
            .iter()
            .map(|t| t.path.as_os_str().len())
            .sum::<usize>() as f64
            / N as f64;
        eprintln!(
            "10k library: {live} live heap bytes ({:.1} B/track, avg path {avg_path:.0} B, \
             Track {} B, SavedTrack {} B)",
            live as f64 / N as f64,
            std::mem::size_of::<Track>(),
            std::mem::size_of::<SavedTrack>(),
        );
        assert_eq!(tracks.len(), N);
        assert_eq!(track_index.len(), N);
        assert_eq!(queue.len() + queue_base.len(), 2 * N);
        assert_eq!(favorites.len(), N / 5);
        assert_eq!(playlist.tracks.len(), N);
        assert_eq!(filtered.len(), N);
        // Interning budget: ~43% under the pre-interning baseline
        // (9,077,338 B) with headroom for allocator/table variation.
        assert!(live < 5_200_000, "10k library heap grew to {live} B");
        std::hint::black_box((&tracks, &track_index, &queue, &playlist));
    }

    #[test]
    fn cover_shapes_tessellate_without_mesh_texture_panic() {
        // Regression: cover art used to be one RectShape with both a
        // fill texture and a stroke. epaint tessellates the stroke
        // into the textured mesh via colored_vertex, whose
        // debug_assert (mesh texture == default) panicked debug
        // builds as soon as a track with art played. Tessellating
        // the real shapes here exercises that path in test builds
        // (debug_assertions on), at both painted sizes.
        for (edge, rounding) in [(144.0_f32, 20.0_f32), (38.0, 11.0)] {
            let rect = egui::Rect::from_min_size(egui::pos2(4.0, 4.0), egui::vec2(edge, edge));
            let shapes = cover_shapes(rect, rounding, egui::TextureId::Managed(42), [200, 100]);
            // Textured fill carries no stroke; border carries no texture.
            match &shapes[0] {
                egui::Shape::Rect(r) => {
                    assert_eq!(r.fill_texture_id, egui::TextureId::Managed(42));
                    assert!(r.stroke.is_empty());
                }
                other => panic!("expected rect, got {other:?}"),
            }
            match &shapes[1] {
                egui::Shape::Rect(r) => {
                    assert_eq!(r.fill_texture_id, egui::TextureId::default());
                    assert!(!r.stroke.is_empty());
                }
                other => panic!("expected rect, got {other:?}"),
            }
            let mut tessellator = egui::epaint::Tessellator::new(
                1.0,
                egui::epaint::TessellationOptions::default(),
                [1024, 1024],
                Vec::new(),
            );
            let prims = tessellator.tessellate_shapes(
                shapes
                    .into_iter()
                    .map(|shape| egui::epaint::ClippedShape {
                        clip_rect: egui::Rect::EVERYTHING,
                        shape,
                    })
                    .collect(),
            );
            let meshes: Vec<_> = prims
                .iter()
                .filter_map(|p| match &p.primitive {
                    egui::epaint::Primitive::Mesh(mesh) => Some(mesh),
                    egui::epaint::Primitive::Callback(_) => None,
                })
                .collect();
            // One mesh per texture: cover texture + default (border).
            assert_eq!(meshes.len(), 2, "edge {edge}");
            assert!(meshes
                .iter()
                .any(|m| m.texture_id == egui::TextureId::Managed(42) && !m.is_empty()));
            assert!(meshes
                .iter()
                .any(|m| m.texture_id == egui::TextureId::default() && !m.is_empty()));
        }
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

    #[test]
    fn fuzz_m3u_parse_never_panics_and_entries_are_bounded() {
        let lines = [
            "#EXTM3U",
            "#EXTINF:123,Artist - Song",
            "#EXTINF:-1,",
            "#EXTINF:abc",
            "#EXTINF:",
            "# comment",
            "",
            "   ",
            "/music/a b.mp3",
            "relative/b.flac",
            "../c.mp3",
            "./d.mp3",
            "sub\\win.mp3",
            "C:\\Music\\Song.mp3",
            "https://example.com/stream.mp3",
            "http://x/y",
            "rtsp://x",
            "data:audio/mp3;base64,AAAA",
            "spotify:track:123",
            "file:///music/My%20Song.flac",
            "file://localhost/music/a.mp3",
            "file://evilhost/music/a.mp3",
            "file:relative.mp3",
            "file:",
            "file://",
            ".",
            "..",
            "sub/..",
            "/",
            "a.mp3\u{0}b",
            "\u{feff}/music/bom.mp3",
            "%2e%2e",
            "file:///%2e%2e",
            "12:30 song.mp3",
            "🎵/مرغ سحر.flac",
            "#EXTINF:999999999999999999,Long - Title",
            "a:b",
            "://missing-scheme",
        ];
        let mut rng = Fuzz(0x5eed_0030);
        let base = Path::new("/music/lists");
        for _ in 0..2_000 {
            let text: String = (0..rng.below(30))
                .map(|_| lines[rng.below(lines.len())])
                .collect::<Vec<_>>()
                .join(if rng.below(2) == 0 { "\n" } else { "\r\n" });
            let parsed = parse_m3u(&text, base);
            assert!(parsed.entries.len() <= MAX_M3U_ENTRIES);
            for (path, title) in &parsed.entries {
                assert!(
                    path.file_name().is_some(),
                    "directory entry {path:?} from {text:?}"
                );
                assert!(!path.as_os_str().is_empty());
                // Remote/scheme entries never become local paths.
                let shown = path.to_string_lossy();
                assert!(
                    !shown.contains("example.com") && !shown.contains("evilhost"),
                    "scheme entry leaked: {shown}"
                );
                if let Some(title) = title {
                    assert!(title.chars().count() <= MAX_M3U_TITLE_CHARS);
                    assert!(!title.chars().any(|c| c.is_control()));
                    assert!(!title.trim().is_empty());
                }
            }
            // Decoding arbitrary bytes never panics.
            let bytes: Vec<u8> = (0..rng.below(200)).map(|_| rng.next() as u8).collect();
            let _ = decode_playlist_bytes(&bytes);
            let _ = percent_decode(&text);
            let _ = m3u_scheme(&text);
        }
        // UTF-32 with BOM (Android parity): both endian forms decode
        // to the same text instead of NUL-riddled UTF-16.
        let sample = "#EXTM3U\n/music/مرغ سحر.flac\n";
        let mut le = vec![0xff, 0xfe, 0x00, 0x00];
        for c in sample.chars() {
            le.extend_from_slice(&(c as u32).to_le_bytes());
        }
        assert_eq!(decode_playlist_bytes(&le), sample);
        let mut be = vec![0x00, 0x00, 0xfe, 0xff];
        for c in sample.chars() {
            be.extend_from_slice(&(c as u32).to_be_bytes());
        }
        assert_eq!(decode_playlist_bytes(&be), sample);
        // Odd trailing bytes / lone surrogates degrade lossily.
        assert_eq!(decode_playlist_bytes(&[0xff, 0xfe, 0x41]), "");
        let _ = decode_playlist_bytes(&[0xff, 0xfe, 0x00, 0xd8, 0x41, 0x00]);
        let _ = decode_playlist_bytes(&[0xff, 0xfe, 0x00, 0x00, 0xff, 0xff, 0x11, 0x00]);
    }

    #[test]
    fn fuzz_m3u_export_round_trip_and_field_sanitizing() {
        let mut rng = Fuzz(0x5eed_0031);
        let labels = [
            "Artist",
            "مرغ سحر",
            "a\nb\rc",
            "nul\u{0}byte",
            "tab\there",
            "#hash",
            "comma, here",
            "🎵",
            "",
            "  spaced  ",
            "bell\u{7}",
        ];
        for _ in 0..500 {
            let count = rng.below(8);
            let mut list = playlist("fuzz");
            for i in 0..count {
                list.tracks.push(SavedTrack {
                    path: SharedPath::from(format!("/music/track {i}.mp3").as_str()),
                    title: std::sync::Arc::from(labels[rng.below(labels.len())]),
                    artist: std::sync::Arc::from(labels[rng.below(labels.len())]),
                });
            }
            let durations = [
                None,
                Some(0.0),
                Some(-5.0),
                Some(f64::NAN),
                Some(f64::INFINITY),
                Some(123.6),
                Some(1e30),
            ];
            let duration = durations[rng.below(durations.len())];
            let text = format_m3u_export(&list, &|_| duration);
            // Exactly one EXTINF + one path line per track: a nasty
            // tag can never inject extra entries or NULs.
            assert_eq!(text.lines().count(), 1 + count * 2, "{text:?}");
            assert!(
                !text.chars().any(|c| c.is_control() && c != '\n'),
                "{text:?}"
            );
            let parsed = parse_m3u(&text, Path::new("/"));
            assert_eq!(parsed.entries.len(), count, "{text:?}");
            for (i, (path, _)) in parsed.entries.iter().enumerate() {
                assert_eq!(path, &PathBuf::from(format!("/music/track {i}.mp3")));
            }
            assert_eq!(sanitize_m3u_field("a\u{0}b\u{7}c\nd"), "a b c d");
        }
    }

    #[test]
    fn fuzz_export_name_and_playlist_name_are_safe() {
        let pieces = [
            "CON",
            "com1",
            "LPT9",
            "aux.txt",
            "a/b",
            "a\\b",
            "..",
            ".",
            " ",
            "\u{200c}",
            "🎵",
            "name.",
            "a:b*c?d\"e<f>g|h",
            "\u{1}",
            "علاقه‌مندی‌ها",
            "x",
        ];
        let mut rng = Fuzz(0x5eed_0032);
        for _ in 0..4_000 {
            let name: String = (0..rng.below(8))
                .map(|_| pieces[rng.below(pieces.len())])
                .collect();
            let exported = sanitize_export_name(&name);
            assert!(!exported.is_empty(), "empty export name for {name:?}");
            assert!(exported.chars().count() <= 81, "{exported:?}");
            assert!(
                !exported.chars().any(|c| matches!(
                    c,
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                ) || (c as u32) < 0x20),
                "unsafe export name {exported:?} from {name:?}"
            );
            assert!(!exported.ends_with(['.', ' ']), "{exported:?}");
            let stem = exported
                .split('.')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_uppercase();
            assert!(
                !matches!(
                    stem.as_str(),
                    "CON"
                        | "PRN"
                        | "AUX"
                        | "NUL"
                        | "COM1"
                        | "COM2"
                        | "COM3"
                        | "COM4"
                        | "COM5"
                        | "COM6"
                        | "COM7"
                        | "COM8"
                        | "COM9"
                        | "LPT1"
                        | "LPT2"
                        | "LPT3"
                        | "LPT4"
                        | "LPT5"
                        | "LPT6"
                        | "LPT7"
                        | "LPT8"
                        | "LPT9"
                ),
                "reserved export name {exported:?}"
            );
            // Playlist names: capped, single-line, invisible-only is blank.
            let cleaned = clean_playlist_name(&name);
            assert!(cleaned.chars().count() <= 80);
            assert!(!cleaned.chars().any(|c| c.is_control()));
        }
        assert_eq!(clean_playlist_name("\u{200c}"), "");
        assert_eq!(clean_playlist_name("\u{00a0}"), "");
        // Invisible padding must not eat the 80-char cap.
        assert_eq!(
            clean_playlist_name(&format!("{}Road", "\u{200c}".repeat(100))),
            "Road"
        );
        assert_eq!(
            clean_tag_value(&format!("{}Song", "\u{200b}".repeat(400))).as_deref(),
            Some("Song")
        );
        assert_eq!(sanitize_export_name("\u{200c}"), "Playlist");
    }

    #[test]
    fn sr_text_unshapes_persian_for_screen_readers() {
        // Every Persian UI string: shaped for display, then unshaped
        // for AccessKit, must come back in logical order with base
        // letters (punctuation spacing may differ, wording may not).
        fn normalize(text: &str) -> String {
            text.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .replace('\u{200c}', "")
        }
        for (key, _en, fa) in i18n::ALL {
            let shaped = i18n::shape(fa);
            let spoken = sr_text(&shaped);
            assert_eq!(
                normalize(&spoken),
                normalize(fa),
                "sr_text round-trip failed for {key}: {spoken:?} vs {fa:?}"
            );
            assert!(
                !spoken
                    .chars()
                    .any(|c| ('\u{fb50}'..='\u{feff}').contains(&c)),
                "presentation forms left for {key}: {spoken:?}"
            );
        }
        // Latin and already-logical Persian pass through unchanged.
        // Arabic Extended-A letters unshape as Arabic, not Latin.
        let logical = "\u{633}\u{644}\u{627}\u{645} \u{08a0}";
        assert_eq!(sr_text(&i18n::shape(logical)), logical);
        assert_eq!(sr_text("Play"), "Play");
        assert_eq!(sr_text("پخش"), "پخش");
        assert_eq!(sr_text("GitHub — SAMYARBAHRAMI"), "GitHub — SAMYARBAHRAMI");
    }

    #[test]
    fn palette_text_contrast_meets_wcag_aa() {
        fn luminance(c: egui::Color32) -> f64 {
            let channel = |v: u8| {
                let v = v as f64 / 255.0;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
        }
        fn ratio(fg: egui::Color32, bg: egui::Color32) -> f64 {
            let (a, b) = (luminance(fg), luminance(bg));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        }
        // Every text colour on every surface it is drawn on must
        // reach WCAG AA 4.5:1 for normal text — including the
        // lightest widget fills (weak/hover) text can land on.
        for fg in [TEXT, MUTED, QUIET, ACCENT, MINT, DANGER] {
            for bg in [
                BG,
                SURFACE,
                SURFACE_RAISED,
                egui::Color32::from_rgb(0x2e, 0x2b, 0x40),
                egui::Color32::from_rgb(0x2b, 0x29, 0x3d),
            ] {
                assert!(
                    ratio(fg, bg) >= 4.5,
                    "contrast {:.2} for {fg:?} on {bg:?}",
                    ratio(fg, bg)
                );
            }
        }
        // Dark text on filled accent buttons.
        assert!(ratio(ON_ACCENT, ACCENT) >= 4.5);
        assert!(ratio(ON_ACCENT, ACCENT_STRONG) >= 4.5);
        // Light text on the pressed/selection fill.
        assert!(ratio(TEXT, ACCENT_DEEP) >= 4.5);
    }
    #[test]
    fn min_inner_size_fits_small_and_high_dpi_monitors() {
        let v = egui::vec2;
        // Large monitor, 100% zoom: the preferred minimum.
        assert_eq!(
            min_inner_size_points(Some(v(1920.0, 1080.0)), 1.0),
            v(980.0, 640.0)
        );
        // 1366x768 at 150% OS scaling = 910x512 logical: the
        // minimum must not exceed the screen.
        assert_eq!(
            min_inner_size_points(Some(v(910.0, 512.0)), 1.0),
            v(910.0, 512.0)
        );
        // 200% UI zoom on 1920x1080 (960x540 points): physical
        // minimum stays 980x640 logical, i.e. 490x320 points —
        // zooming in never forces the window to grow.
        assert_eq!(
            min_inner_size_points(Some(v(960.0, 540.0)), 2.0),
            v(490.0, 320.0)
        );
        // 200% zoom on the small display above (455x256 points):
        // capped to the monitor.
        assert_eq!(
            min_inner_size_points(Some(v(455.0, 256.0)), 2.0),
            v(455.0, 256.0)
        );
        // Zoomed out: same layout width in points, smaller window.
        let out = min_inner_size_points(Some(v(3200.0, 1800.0)), 0.6);
        assert!((out.x - 980.0).abs() < 0.01 && (out.y - 640.0).abs() < 0.01);
        // No monitor info (Wayland): still zoom-corrected.
        assert_eq!(min_inner_size_points(None, 1.0), v(980.0, 640.0));
        assert_eq!(min_inner_size_points(None, 2.0), v(490.0, 320.0));
        // Degenerate values never produce a degenerate minimum.
        assert_eq!(
            min_inner_size_points(Some(v(0.0, -1.0)), f32::NAN),
            v(980.0, 640.0)
        );
    }

    #[test]
    fn file_uri_args_decode_to_local_paths() {
        let parse = |args: &[&str]| {
            parse_cli_args(
                args.iter()
                    .map(std::ffi::OsString::from)
                    .collect::<Vec<_>>(),
            )
        };
        #[cfg(not(windows))]
        {
            assert_eq!(
                parse(&["file:///music/a%20b.mp3"]),
                Ok(CliAction::Run(vec![PathBuf::from("/music/a b.mp3")]))
            );
            assert_eq!(
                parse(&["file://localhost/music/%D8%A2%D9%87%D9%86%DA%AF.flac"]),
                Ok(CliAction::Run(vec![PathBuf::from("/music/آهنگ.flac")]))
            );
            assert_eq!(
                parse(&["file:/music/a+b.mp3"]),
                Ok(CliAction::Run(vec![PathBuf::from("/music/a+b.mp3")]))
            );
            // Non-local host / malformed escape / other scheme:
            // used verbatim as a path (and filtered by import).
            for arg in [
                "file://server/share/a.mp3",
                "file:///music/%zz.mp3",
                "https://example.com/a.mp3",
                "file:relative.mp3",
            ] {
                assert_eq!(parse(&[arg]), Ok(CliAction::Run(vec![PathBuf::from(arg)])));
            }
        }
        #[cfg(windows)]
        {
            assert_eq!(
                parse(&["file:///C:/Music/a%20b.mp3"]),
                Ok(CliAction::Run(vec![PathBuf::from(r"C:\Music\a b.mp3")]))
            );
            assert_eq!(
                parse(&["file://server/share/a.mp3"]),
                Ok(CliAction::Run(vec![PathBuf::from(r"\\server\share\a.mp3")]))
            );
        }
    }
}

//! Legacy (Windows 7/8) copy of main media_session.rs: the Linux
//! MPRIS half uses zbus 4 spellings (marked `legacy:`); otherwise
//! verbatim from the main build. Keep the two in sync.
//!
//! OS media-session integration: Windows SMTC (System Media Transport
//! Controls) and Linux MPRIS over D-Bus, so hardware media keys, the
//! Windows volume flyout / lock screen, KDE/GNOME media widgets,
//! `playerctl` and Bluetooth headsets can see and control Samava while
//! it is in the background. See docs/MEDIA_SESSION.md for the design
//! notes, the dependency audit and the manual test checklist.
//!
//! Dependency budget (Samava stays small and fully offline):
//! * Linux uses `zbus`, which is *already* linked into the Linux build
//!   via rfd -> ashpd (the xdg-portal file dialog). Declaring it
//!   directly adds no crate to Cargo.lock; it only stops the object
//!   server half of the already-present library being dead-stripped.
//! * Windows uses no crate at all: the WinRT SMTC interfaces are
//!   called through hand-written COM vtables, and `combase.dll` is
//!   loaded dynamically at runtime. That dynamic load is what keeps
//!   the Windows 7/8 legacy build starting on Windows 7 (which has
//!   no combase.dll / SMTC): creation simply fails, the session stays
//!   inactive, and the existing foreground media-key polling in
//!   main.rs remains the fallback. On Windows 8.1 the base SMTC
//!   works; the timeline/shuffle/repeat requests (SMTC2, Windows 10+)
//!   are used only when QueryInterface for them succeeds.
//! * macOS / other platforms: inactive stub (MPRemoteCommandCenter
//!   would need Objective-C FFI; documented, not implemented).
//!
//! Threading: commands arrive on platform threads (zbus executor /
//! WinRT event invocation) and are handed to the UI thread over an
//! mpsc channel; the `wake` callback (egui repaint request) makes
//! the UI drain them promptly even while idle/paused. State flows
//! the other way via `publish`, called from the UI tick; identical
//! states are de-duplicated here so callers may publish every frame.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::time::Instant;

/// Repaint request handed to platform threads. Must be cheap and
/// callable from any thread (egui's `Context::request_repaint` is).
pub type WakeFn = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

impl PlaybackStatus {
    /// MPRIS `PlaybackStatus` string.
    #[cfg(any(target_os = "linux", test))]
    pub fn mpris(self) -> &'static str {
        match self {
            PlaybackStatus::Playing => "Playing",
            PlaybackStatus::Paused => "Paused",
            PlaybackStatus::Stopped => "Stopped",
        }
    }

    /// WinRT `MediaPlaybackStatus` value
    /// (Closed=0, Changing=1, Stopped=2, Playing=3, Paused=4).
    #[cfg(any(windows, test))]
    pub fn smtc(self) -> i32 {
        match self {
            PlaybackStatus::Stopped => 2,
            PlaybackStatus::Playing => 3,
            PlaybackStatus::Paused => 4,
        }
    }
}

/// Snapshot of everything the OS session displays / gates on.
/// `track_key` is an opaque identity for the current track (the file
/// path); it is only hashed (MPRIS track id) or compared, never sent
/// to the OS verbatim.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct MediaState {
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub status: PlaybackStatus,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub can_seek: bool,
    /// 0.0..=1.0 (MPRIS Volume; SMTC has no volume control).
    pub volume: f64,
    pub shuffle: bool,
    /// Repeat-one (MPRIS LoopStatus "Track", SMTC AutoRepeatMode Track).
    pub repeat: bool,
}

impl MediaState {
    /// Everything the OS displays is identical; only the polled
    /// position moved. Lets the Linux publish refresh just the
    /// position in the shared snapshot instead of cloning the
    /// whole state (four strings) on every playing frame.
    pub fn same_except_position(&self, other: &MediaState) -> bool {
        self.track_key == other.track_key
            && self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.status == other.status
            && self.duration_secs == other.duration_secs
            && self.can_play == other.can_play
            && self.can_pause == other.can_pause
            && self.can_next == other.can_next
            && self.can_previous == other.can_previous
            && self.can_seek == other.can_seek
            && self.volume == other.volume
            && self.shuffle == other.shuffle
            && self.repeat == other.repeat
    }

    pub fn has_track(&self) -> bool {
        !self.track_key.is_empty()
    }

    /// MPRIS LoopStatus string. Samava has repeat-one only, never
    /// repeat-playlist, so "Playlist" is never reported.
    #[cfg(any(target_os = "linux", test))]
    pub fn loop_status(&self) -> &'static str {
        if self.repeat {
            "Track"
        } else {
            "None"
        }
    }
}

/// MPRIS `LoopStatus` setter value -> repeat-one on/off. "Playlist"
/// (repeat-all) maps to repeat-one, the closest Samava has; anything
/// unrecognised is `None` (ignore the write) rather than repeat-on.
#[cfg(any(target_os = "linux", test))]
pub fn parse_loop_status(value: &str) -> Option<bool> {
    match value {
        "None" => Some(false),
        "Track" | "Playlist" => Some(true),
        _ => None,
    }
}

/// WinRT `MediaPlaybackAutoRepeatMode` -> repeat-one on/off
/// (None=0, Track=1, List=2; List maps to repeat-one). Out-of-range
/// values are `None` (ignore), not repeat-on.
#[cfg(any(windows, test))]
pub fn smtc_repeat(mode: i32) -> Option<bool> {
    match mode {
        0 => Some(false),
        1 | 2 => Some(true),
        _ => None,
    }
}

/// A control request from the OS session, applied on the UI thread.
/// Some variants are only produced on one platform (Raise/Quit/
/// SetVolume are MPRIS-only), hence the dead-code allowance.
#[derive(Clone, Copy, PartialEq, Debug)]
#[allow(dead_code)]
pub enum MediaCommand {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    /// Absolute position in seconds (MPRIS SetPosition, SMTC seek).
    SeekTo(f64),
    /// Relative offset in seconds (MPRIS Seek).
    SeekBy(f64),
    /// 0.0..=1.0 (MPRIS Volume setter).
    SetVolume(f64),
    SetShuffle(bool),
    SetRepeat(bool),
    /// Bring the window to the front (MPRIS Raise).
    Raise,
    /// Close the app (MPRIS Quit).
    Quit,
}

/// Seconds -> MPRIS microseconds, clamped to a sane non-negative
/// range (NaN/infinity from a broken decoder must never reach D-Bus).
#[cfg(any(target_os = "linux", test))]
pub fn micros(secs: f64) -> i64 {
    if !secs.is_finite() || secs <= 0.0 {
        0
    } else {
        (secs * 1_000_000.0).min(i64::MAX as f64) as i64
    }
}

/// Seconds -> WinRT TimeSpan ticks (100 ns units), clamped likewise.
#[cfg(any(windows, test))]
pub fn timespan_ticks(secs: f64) -> i64 {
    if !secs.is_finite() || secs <= 0.0 {
        0
    } else {
        (secs * 10_000_000.0).min(i64::MAX as f64) as i64
    }
}

/// MPRIS `mpris:trackid` object path for a track key. The path itself
/// must not leak the file path, so it is a hash; the empty key maps
/// to the spec's NoTrack path. `DefaultHasher::new` uses fixed keys,
/// so the id is stable across calls and runs for the same file.
#[cfg(any(target_os = "linux", test))]
pub fn track_object_path(track_key: &str) -> String {
    if track_key.is_empty() {
        return "/org/mpris/MediaPlayer2/TrackList/NoTrack".to_string();
    }
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    track_key.hash(&mut hasher);
    format!("/org/mpris/MediaPlayer2/Track/t{:016x}", hasher.finish())
}

/// Did the position jump discontinuously (a seek, not playback)?
/// `elapsed_secs` is wall time since `prev` was published. Used for
/// the MPRIS Seeked signal and for refreshing the SMTC timeline
/// (which otherwise extrapolates on its own). A track change is not
/// a seek: clients re-read metadata/position for the new track.
pub fn seek_detected(prev: &MediaState, elapsed_secs: f64, next: &MediaState) -> bool {
    if prev.track_key != next.track_key || !next.has_track() {
        return false;
    }
    let expected = if prev.status == PlaybackStatus::Playing {
        prev.position_secs + elapsed_secs.max(0.0)
    } else {
        prev.position_secs
    };
    (next.position_secs - expected).abs() > 1.5
}

/// Which MPRIS Player properties changed between two states, for the
/// PropertiesChanged signal. Position is deliberately absent: the
/// spec forbids signalling it (clients poll it / listen for Seeked).
#[cfg(any(target_os = "linux", test))]
pub fn changed_mpris_properties(prev: Option<&MediaState>, next: &MediaState) -> Vec<&'static str> {
    let Some(prev) = prev else {
        return vec![
            "PlaybackStatus",
            "LoopStatus",
            "Shuffle",
            "Metadata",
            "Volume",
            "CanGoNext",
            "CanGoPrevious",
            "CanPlay",
            "CanPause",
            "CanSeek",
        ];
    };
    let mut changed = Vec::new();
    if prev.status != next.status {
        changed.push("PlaybackStatus");
    }
    if prev.repeat != next.repeat {
        changed.push("LoopStatus");
    }
    if prev.shuffle != next.shuffle {
        changed.push("Shuffle");
    }
    if prev.track_key != next.track_key
        || prev.title != next.title
        || prev.artist != next.artist
        || prev.album != next.album
        || prev.duration_secs != next.duration_secs
    {
        changed.push("Metadata");
    }
    if prev.volume != next.volume {
        changed.push("Volume");
    }
    if prev.can_next != next.can_next {
        changed.push("CanGoNext");
    }
    if prev.can_previous != next.can_previous {
        changed.push("CanGoPrevious");
    }
    if prev.can_play != next.can_play {
        changed.push("CanPlay");
    }
    if prev.can_pause != next.can_pause {
        changed.push("CanPause");
    }
    if prev.can_seek != next.can_seek {
        changed.push("CanSeek");
    }
    changed
}

/// MPRIS properties whose shared snapshot disagrees with the
/// authoritative UI state. Property setters mutate the shared
/// snapshot optimistically (so an immediate getter is current)
/// before the command reaches the UI; if that command is dropped
/// (full queue) or rounded away (volume 0.333 -> 33%), the
/// snapshot would otherwise keep reporting a value the player
/// never adopted, because a position-only publish does not
/// replace it and `changed_mpris_properties` compares UI states,
/// not the snapshot. Publish reconciles these and signals them.
#[cfg(any(target_os = "linux", test))]
pub fn mpris_divergent_properties(shared: &MediaState, next: &MediaState) -> Vec<&'static str> {
    let mut divergent = Vec::new();
    if shared.repeat != next.repeat {
        divergent.push("LoopStatus");
    }
    if shared.shuffle != next.shuffle {
        divergent.push("Shuffle");
    }
    if shared.volume != next.volume {
        divergent.push("Volume");
    }
    divergent
}

/// WinRT `SystemMediaTransportControlsButton` -> command
/// (Play=0, Pause=1, Stop=2, Record=3, FastForward=4, Rewind=5,
/// Next=6, Previous=7, ChannelUp=8, ChannelDown=9). FastForward /
/// Rewind are reported as 10 s seeks; Samava never enables the
/// record/channel buttons, so those map to None.
#[cfg(any(windows, test))]
pub fn smtc_button_command(button: i32) -> Option<MediaCommand> {
    match button {
        0 => Some(MediaCommand::Play),
        1 => Some(MediaCommand::Pause),
        2 => Some(MediaCommand::Stop),
        4 => Some(MediaCommand::SeekBy(10.0)),
        5 => Some(MediaCommand::SeekBy(-10.0)),
        6 => Some(MediaCommand::Next),
        7 => Some(MediaCommand::Previous),
        _ => None,
    }
}

/// The live OS session (or an inactive stub when unavailable).
pub struct MediaSession {
    commands_rx: Receiver<MediaCommand>,
    platform: platform::Platform,
    last: Option<MediaState>,
    last_published_at: Instant,
}

impl MediaSession {
    /// Create the session. `hwnd` is the Win32 window handle on
    /// Windows (SMTC is per-window for desktop apps) and ignored
    /// elsewhere. Never fails: any platform error leaves an inactive
    /// session and the app behaves exactly as before.
    pub fn new(wake: WakeFn, hwnd: Option<isize>) -> Self {
        // Bounded: commands arrive from other local processes
        // (any session-bus client can call MPRIS methods), so an
        // unbounded queue let a flooding client grow memory and
        // then freeze the UI draining millions of stale commands.
        // 64 is far beyond any human/headset burst; excess is
        // dropped in CommandSink::send, never blocking the
        // platform thread.
        let (tx, rx) = sync_channel(COMMAND_QUEUE);
        let platform = platform::Platform::new(tx, wake, hwnd);
        MediaSession {
            commands_rx: rx,
            platform,
            last: None,
            last_published_at: Instant::now(),
        }
    }

    /// True when the OS session is live and owns the media keys.
    /// On Windows this disables the foreground key polling fallback,
    /// which would otherwise double-trigger every press.
    pub fn is_active(&self) -> bool {
        self.platform.is_active()
    }

    /// Drain pending OS commands into `out` (UI thread).
    pub fn drain_commands(&mut self, out: &mut Vec<MediaCommand>) {
        while let Ok(command) = self.commands_rx.try_recv() {
            out.push(command);
        }
    }

    /// Publish the current state. Cheap to call every frame: the
    /// platform layer is only touched when something it displays
    /// actually changed (position drift alone only refreshes the
    /// silently-polled MPRIS Position value).
    pub fn publish(&mut self, state: MediaState) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_published_at).as_secs_f64();
        let seeked = self
            .last
            .as_ref()
            .map(|prev| seek_detected(prev, elapsed, &state))
            .unwrap_or(false);
        self.platform
            .publish(self.last.as_ref(), &state, seeked, elapsed);
        self.last = Some(state);
        self.last_published_at = now;
    }

    /// Tear the session down (app exit): disables SMTC / releases
    /// the MPRIS name promptly instead of leaving a ghost player in
    /// the OS UI until the process image disappears.
    pub fn shutdown(&mut self) {
        self.platform.shutdown();
        self.last = None;
    }
}

/// Pending OS commands buffered for the UI thread (see
/// `MediaSession::new` for why this is bounded).
const COMMAND_QUEUE: usize = 64;

/// Command sender shared with platform threads: queue + wake the UI.
#[cfg(any(target_os = "linux", windows))]
#[derive(Clone)]
struct CommandSink {
    tx: SyncSender<MediaCommand>,
    wake: WakeFn,
}

#[cfg(any(target_os = "linux", windows))]
impl CommandSink {
    fn send(&self, command: MediaCommand) {
        // try_send, never send: a full queue drops the excess
        // instead of blocking the D-Bus/WinRT thread (which would
        // stall property getters / event delivery) or queueing
        // without bound. No wake on drop — the 64 queued commands
        // already woke the UI, and it drains them all per frame.
        if self.tx.try_send(command).is_ok() {
            (self.wake)();
        }
    }
}

// ---------------------------------------------------------------------------
// Linux: MPRIS (org.mpris.MediaPlayer2) over the session D-Bus, via the
// zbus copy already linked for rfd's xdg-portal file dialog.
// ---------------------------------------------------------------------------
#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

    const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
    const BUS_NAME: &str = "org.mpris.MediaPlayer2.samava";
    const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

    pub struct Platform {
        inner: Option<LinuxSession>,
    }

    struct LinuxSession {
        connection: zbus::blocking::Connection,
        shared: Arc<Mutex<MediaState>>,
    }

    /// State shared with the D-Bus interface objects (zbus executor
    /// thread). The UI thread replaces it on every publish; property
    /// getters read it. Locks are held only for a clone/compare, and
    /// interface methods never block on the UI (they queue a command),
    /// so this cannot deadlock against the UI thread.
    type Shared = Arc<Mutex<MediaState>>;

    fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, MediaState> {
        // A poisoned lock only means a panic while publishing; the
        // state is a plain snapshot, safe to keep using.
        shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Any D-Bus-representable value as an OwnedValue (variant).
    fn owned<T>(value: T) -> OwnedValue
    where
        T: Into<zbus::zvariant::Value<'static>> + zbus::zvariant::Type,
    {
        zbus::zvariant::Value::new(value)
            .try_to_owned()
            .expect("plain values always convert to owned")
    }

    fn metadata(state: &MediaState) -> HashMap<String, OwnedValue> {
        let mut map: HashMap<String, OwnedValue> = HashMap::new();
        let track_id = OwnedObjectPath::try_from(track_object_path(&state.track_key))
            .unwrap_or_else(|_| {
                OwnedObjectPath::try_from("/org/mpris/MediaPlayer2/TrackList/NoTrack")
                    .expect("static path is valid")
            });
        map.insert("mpris:trackid".to_string(), owned(track_id));
        if state.has_track() {
            if state.duration_secs > 0.0 {
                map.insert(
                    "mpris:length".to_string(),
                    owned(micros(state.duration_secs)),
                );
            }
            if !state.title.is_empty() {
                map.insert("xesam:title".to_string(), owned(state.title.clone()));
            }
            if !state.artist.is_empty() {
                map.insert(
                    "xesam:artist".to_string(),
                    owned(vec![state.artist.clone()]),
                );
            }
            if !state.album.is_empty() {
                map.insert("xesam:album".to_string(), owned(state.album.clone()));
            }
            // Deliberately no xesam:url: the local file path is the
            // user's business, and no MPRIS client needs it to show
            // or control playback.
        }
        map
    }

    struct RootIface {
        sink: CommandSink,
    }

    // legacy: zbus 4 has no introspection_docs attribute.
    #[zbus::interface(name = "org.mpris.MediaPlayer2")]
    impl RootIface {
        fn raise(&self) {
            self.sink.send(MediaCommand::Raise);
        }

        fn quit(&self) {
            self.sink.send(MediaCommand::Quit);
        }

        #[zbus(property)]
        fn can_quit(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn can_raise(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn has_track_list(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn identity(&self) -> &'static str {
            "Samava"
        }

        #[zbus(property)]
        fn desktop_entry(&self) -> &'static str {
            // Basename of the packaged .desktop file. Only used by
            // clients to find the app icon/name.
            crate::APP_ID
        }

        #[zbus(property)]
        fn supported_uri_schemes(&self) -> Vec<&'static str> {
            // OpenUri is not implemented (see below), so advertise
            // no schemes rather than claiming file:// support.
            Vec::new()
        }

        #[zbus(property)]
        fn supported_mime_types(&self) -> Vec<&'static str> {
            Vec::new()
        }
    }

    struct PlayerIface {
        sink: CommandSink,
        shared: Shared,
    }

    // spawn = false: handle calls in arrival order, so a rapid
    // Next/Previous sequence from a headset cannot be reordered.
    #[zbus::interface(name = "org.mpris.MediaPlayer2.Player", spawn = false)] // legacy: zbus 4
    impl PlayerIface {
        fn next(&self) {
            self.sink.send(MediaCommand::Next);
        }

        fn previous(&self) {
            self.sink.send(MediaCommand::Previous);
        }

        fn pause(&self) {
            self.sink.send(MediaCommand::Pause);
        }

        fn play_pause(&self) {
            self.sink.send(MediaCommand::PlayPause);
        }

        fn stop(&self) {
            self.sink.send(MediaCommand::Stop);
        }

        fn play(&self) {
            self.sink.send(MediaCommand::Play);
        }

        fn seek(&self, offset_micros: i64) {
            self.sink
                .send(MediaCommand::SeekBy(offset_micros as f64 / 1_000_000.0));
        }

        fn set_position(&self, track_id: ObjectPath<'_>, position_micros: i64) {
            // Spec: ignore if the track id is not the current track
            // (the client acted on stale metadata).
            let current = track_object_path(&lock(&self.shared).track_key);
            if track_id.as_str() == current {
                self.sink.send(MediaCommand::SeekTo(
                    position_micros.max(0) as f64 / 1_000_000.0,
                ));
            }
        }

        fn open_uri(&self, _uri: String) -> zbus::fdo::Result<()> {
            // Playing an arbitrary URI would mean importing a file
            // the user did not pick in Samava; not supported.
            Err(zbus::fdo::Error::NotSupported(
                "Samava plays local files chosen in the app".to_string(),
            ))
        }

        #[zbus(signal)]
        async fn seeked(
            // legacy: zbus 4 spelling (zbus 5: SignalEmitter).
            #[zbus(signal_context)] signal_context: &zbus::object_server::SignalContext<'_>,
            position_micros: i64,
        ) -> zbus::Result<()>;

        #[zbus(property)]
        fn playback_status(&self) -> &'static str {
            lock(&self.shared).status.mpris()
        }

        #[zbus(property)]
        fn loop_status(&self) -> &'static str {
            lock(&self.shared).loop_status()
        }

        #[zbus(property)]
        fn set_loop_status(&self, value: String) {
            // "Playlist" (repeat-all) does not exist in Samava; the
            // closest honest mapping is repeat-one on. The getter
            // keeps reporting "Track", and publish() corrects any
            // client that assumed playlist looping. An unrecognised
            // value is ignored, not treated as repeat-on.
            if let Some(repeat) = parse_loop_status(&value) {
                lock(&self.shared).repeat = repeat;
                self.sink.send(MediaCommand::SetRepeat(repeat));
            }
        }

        #[zbus(property)]
        fn rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn set_rate(&self, _value: f64) {
            // Playback rate is fixed at 1.0 (MinimumRate/MaximumRate
            // say so); silently keep it there.
        }

        #[zbus(property)]
        fn shuffle(&self) -> bool {
            lock(&self.shared).shuffle
        }

        #[zbus(property)]
        fn set_shuffle(&self, value: bool) {
            lock(&self.shared).shuffle = value;
            self.sink.send(MediaCommand::SetShuffle(value));
        }

        #[zbus(property)]
        fn metadata(&self) -> HashMap<String, OwnedValue> {
            metadata(&lock(&self.shared))
        }

        #[zbus(property)]
        fn volume(&self) -> f64 {
            lock(&self.shared).volume
        }

        #[zbus(property)]
        fn set_volume(&self, value: f64) {
            let volume = if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                return;
            };
            lock(&self.shared).volume = volume;
            self.sink.send(MediaCommand::SetVolume(volume));
        }

        #[zbus(property(emits_changed_signal = "false"))]
        fn position(&self) -> i64 {
            micros(lock(&self.shared).position_secs)
        }

        #[zbus(property)]
        fn minimum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn maximum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn can_go_next(&self) -> bool {
            lock(&self.shared).can_next
        }

        #[zbus(property)]
        fn can_go_previous(&self) -> bool {
            lock(&self.shared).can_previous
        }

        #[zbus(property)]
        fn can_play(&self) -> bool {
            lock(&self.shared).can_play
        }

        #[zbus(property)]
        fn can_pause(&self) -> bool {
            lock(&self.shared).can_pause
        }

        #[zbus(property)]
        fn can_seek(&self) -> bool {
            lock(&self.shared).can_seek
        }

        #[zbus(property)]
        fn can_control(&self) -> bool {
            true
        }
    }

    impl Platform {
        pub fn new(tx: SyncSender<MediaCommand>, wake: WakeFn, _hwnd: Option<isize>) -> Self {
            Platform {
                inner: LinuxSession::start(CommandSink { tx, wake }),
            }
        }

        pub fn is_active(&self) -> bool {
            self.inner.is_some()
        }

        pub fn publish(
            &mut self,
            prev: Option<&MediaState>,
            next: &MediaState,
            seeked: bool,
            _elapsed_secs: f64,
        ) {
            let Some(session) = &self.inner else { return };
            // Position (and everything else) is always refreshed in
            // the shared snapshot so property getters are current;
            // signals go out only for displayed changes. The common
            // playing frame moves only the position: update that
            // field in place instead of cloning four strings.
            // Capture optimistic-setter divergence before the
            // snapshot is reconciled below, so clients that cached
            // the optimistic value get a correcting signal.
            let divergent = mpris_divergent_properties(&lock(&session.shared), next);
            if prev.is_some_and(|prev| prev.same_except_position(next)) {
                let mut shared = lock(&session.shared);
                shared.position_secs = next.position_secs;
                // The only fields a D-Bus setter can move behind
                // the UI's back; keep the snapshot authoritative.
                shared.volume = next.volume;
                shared.shuffle = next.shuffle;
                shared.repeat = next.repeat;
            } else {
                *lock(&session.shared) = next.clone();
            }
            let mut changed = changed_mpris_properties(prev, next);
            for name in divergent {
                if !changed.contains(&name) {
                    changed.push(name);
                }
            }
            if !changed.is_empty() {
                let mut values: HashMap<String, OwnedValue> = HashMap::new();
                for name in changed {
                    let value = match name {
                        "PlaybackStatus" => owned(next.status.mpris().to_string()),
                        "LoopStatus" => owned(next.loop_status().to_string()),
                        "Shuffle" => owned(next.shuffle),
                        "Metadata" => owned(metadata(next)),
                        "Volume" => owned(next.volume),
                        "CanGoNext" => owned(next.can_next),
                        "CanGoPrevious" => owned(next.can_previous),
                        "CanPlay" => owned(next.can_play),
                        "CanPause" => owned(next.can_pause),
                        "CanSeek" => owned(next.can_seek),
                        _ => continue,
                    };
                    values.insert(name.to_string(), value);
                }
                let _ = session.connection.emit_signal(
                    None::<&str>,
                    OBJECT_PATH,
                    "org.freedesktop.DBus.Properties",
                    "PropertiesChanged",
                    &(PLAYER_IFACE, values, Vec::<String>::new()),
                );
            }
            if seeked {
                let _ = session.connection.emit_signal(
                    None::<&str>,
                    OBJECT_PATH,
                    PLAYER_IFACE,
                    "Seeked",
                    &(micros(next.position_secs),),
                );
            }
        }

        pub fn shutdown(&mut self) {
            if let Some(session) = self.inner.take() {
                let _ = session.connection.release_name(BUS_NAME);
                // Dropping the connection closes the socket; the bus
                // then removes the name even if release raced.
            }
        }
    }

    impl LinuxSession {
        fn start(sink: CommandSink) -> Option<Self> {
            // No session bus (headless, SSH, some containers): stay
            // inactive, exactly like a build without MPRIS.
            let connection = zbus::blocking::Connection::session().ok()?;
            let shared: Shared = Arc::new(Mutex::new(MediaState::default()));
            let server = connection.object_server();
            server
                .at(OBJECT_PATH, RootIface { sink: sink.clone() })
                .ok()?;
            server
                .at(
                    OBJECT_PATH,
                    PlayerIface {
                        sink,
                        shared: shared.clone(),
                    },
                )
                .ok()?;
            drop(server);
            // DoNotQueue: if another Samava instance already owns
            // the name, this instance stays off MPRIS instead of
            // silently taking over (or queueing to take over later).
            let reply = connection
                .request_name_with_flags(BUS_NAME, zbus::fdo::RequestNameFlags::DoNotQueue.into())
                .ok()?;
            if reply != zbus::fdo::RequestNameReply::PrimaryOwner {
                return None;
            }
            Some(LinuxSession { connection, shared })
        }
    }
}

// ---------------------------------------------------------------------------
// Windows: SMTC (Windows.Media.SystemMediaTransportControls) through
// hand-written COM/WinRT vtables. No `windows`/`windows-sys` crate: the
// interface layouts and GUIDs below are the stable WinRT ABI (verified
// against the windows crate's generated bindings, which mirror the
// Windows SDK metadata), and combase.dll is loaded dynamically so the
// binary still starts on Windows 7, where neither combase nor SMTC
// exists. Every failure path leaves the session inactive and the
// foreground media-key polling in main.rs in charge.
// ---------------------------------------------------------------------------
#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};

    type HResult = i32;
    const S_OK: HResult = 0;
    const E_NOINTERFACE: HResult = 0x8000_4002u32 as i32;
    const E_POINTER: HResult = 0x8000_4003u32 as i32;
    /// RPC_E_CHANGED_MODE: apartment already initialized differently
    /// (winit sets up STA); SMTC works from either apartment.
    const RPC_E_CHANGED_MODE: HResult = 0x8001_0106u32 as i32;

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Guid {
        Guid {
            data1,
            data2,
            data3,
            data4,
        }
    }

    const IID_IUNKNOWN: Guid = guid(
        0x0000_0000,
        0x0000,
        0x0000,
        [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    );
    const IID_IAGILE_OBJECT: Guid = guid(
        0x94ea_2b94,
        0xe9cc,
        0x49e0,
        [0xc0, 0xff, 0xee, 0x64, 0xca, 0x8f, 0x5b, 0x90],
    );
    /// ISystemMediaTransportControlsInterop (desktop GetForWindow).
    const IID_SMTC_INTEROP: Guid = guid(
        0xddb0_472d,
        0xc911,
        0x4a1f,
        [0x86, 0xd9, 0xdc, 0x3d, 0x71, 0xa9, 0x5f, 0x5a],
    );
    /// ISystemMediaTransportControls.
    const IID_SMTC: Guid = guid(
        0x99fa_3ff4,
        0x1742,
        0x42a6,
        [0x90, 0x2e, 0x08, 0x7d, 0x41, 0xf9, 0x65, 0xec],
    );
    /// ISystemMediaTransportControls2 (Windows 10+: timeline,
    /// shuffle/repeat). QueryInterface fails on 8.1; handled.
    const IID_SMTC2: Guid = guid(
        0xea98_d2f6,
        0x7f3c,
        0x4af2,
        [0xa5, 0x86, 0x72, 0x88, 0x98, 0x08, 0xef, 0xb1],
    );
    /// ISystemMediaTransportControlsTimelineProperties.
    const IID_TIMELINE: Guid = guid(
        0x5125_316a,
        0xc3a2,
        0x475b,
        [0x85, 0x07, 0x93, 0x53, 0x4d, 0xc8, 0x8f, 0x15],
    );
    /// IMusicDisplayProperties2 (AlbumTitle; Windows 8.1+).
    const IID_MUSIC_PROPS2: Guid = guid(
        0x0036_8462,
        0x97d3,
        0x44b9,
        [0xb0, 0x0f, 0x00, 0x8a, 0xfc, 0xef, 0xaf, 0x18],
    );

    // TypedEventHandler<SystemMediaTransportControls, *EventArgs>
    // IIDs. WinRT parameterized-interface IIDs are a SHA-1 (UUIDv5
    // style) of the type signature
    //   pinterface({9de1c534-6ae1-11e0-84e1-18a905bcc53f};
    //     rc(Windows.Media.SystemMediaTransportControls;{99fa3ff4-...});
    //     rc(Windows.Media.<ArgsClass>;{<args iid>}))
    // with the WinRT namespace prefix; computed offline from the SDK
    // signatures (see docs/MEDIA_SESSION.md) and cross-checked
    // against the windows crate's GUID::from_signature algorithm.
    const IID_HANDLER_BUTTON: Guid = guid(
        0x0557_e996,
        0x7b23,
        0x5bae,
        [0xaa, 0x81, 0xea, 0x0d, 0x67, 0x11, 0x43, 0xa4],
    );
    const IID_HANDLER_POSITION: Guid = guid(
        0x44e3_4f15,
        0xbdc0,
        0x50a7,
        [0xac, 0xe4, 0x39, 0xe9, 0x1f, 0xb7, 0x53, 0xf1],
    );
    const IID_HANDLER_SHUFFLE: Guid = guid(
        0x17ec_ea80,
        0x27e4,
        0x5dae,
        [0xab, 0xb4, 0xc8, 0x58, 0xad, 0x1c, 0x53, 0x07],
    );
    const IID_HANDLER_REPEAT: Guid = guid(
        0xa621_4bde,
        0x02d5,
        0x55b3,
        [0xab, 0x0d, 0xc6, 0x03, 0x1b, 0x70, 0xda, 0x01],
    );

    // --- COM vtable layouts (IInspectable = IUnknown + 3) ---

    type QueryInterfaceFn =
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult;
    type AddRefFn = unsafe extern "system" fn(*mut c_void) -> u32;
    type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface: QueryInterfaceFn,
        add_ref: AddRefFn,
        release: ReleaseFn,
    }

    #[repr(C)]
    struct IInspectableVtbl {
        base: IUnknownVtbl,
        get_iids: unsafe extern "system" fn(*mut c_void, *mut u32, *mut *mut Guid) -> HResult,
        get_runtime_class_name: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult,
        get_trust_level: unsafe extern "system" fn(*mut c_void, *mut i32) -> HResult,
    }

    /// ISystemMediaTransportControlsInterop: one method after
    /// IInspectable.
    #[repr(C)]
    struct InteropVtbl {
        base: IInspectableVtbl,
        get_for_window:
            unsafe extern "system" fn(*mut c_void, isize, *const Guid, *mut *mut c_void) -> HResult,
    }

    type GetBoolFn = unsafe extern "system" fn(*mut c_void, *mut bool) -> HResult;
    type SetBoolFn = unsafe extern "system" fn(*mut c_void, bool) -> HResult;
    type GetI32Fn = unsafe extern "system" fn(*mut c_void, *mut i32) -> HResult;
    type SetI32Fn = unsafe extern "system" fn(*mut c_void, i32) -> HResult;
    type GetObjectFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult;
    type AddHandlerFn = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HResult;
    type RemoveHandlerFn = unsafe extern "system" fn(*mut c_void, i64) -> HResult;

    /// ISystemMediaTransportControls, in SDK declaration order.
    #[repr(C)]
    struct SmtcVtbl {
        base: IInspectableVtbl,
        get_playback_status: GetI32Fn,
        set_playback_status: SetI32Fn,
        get_display_updater: GetObjectFn,
        get_sound_level: GetI32Fn,
        get_is_enabled: GetBoolFn,
        set_is_enabled: SetBoolFn,
        get_is_play_enabled: GetBoolFn,
        set_is_play_enabled: SetBoolFn,
        get_is_stop_enabled: GetBoolFn,
        set_is_stop_enabled: SetBoolFn,
        get_is_pause_enabled: GetBoolFn,
        set_is_pause_enabled: SetBoolFn,
        get_is_record_enabled: GetBoolFn,
        set_is_record_enabled: SetBoolFn,
        get_is_fast_forward_enabled: GetBoolFn,
        set_is_fast_forward_enabled: SetBoolFn,
        get_is_rewind_enabled: GetBoolFn,
        set_is_rewind_enabled: SetBoolFn,
        get_is_previous_enabled: GetBoolFn,
        set_is_previous_enabled: SetBoolFn,
        get_is_next_enabled: GetBoolFn,
        set_is_next_enabled: SetBoolFn,
        get_is_channel_up_enabled: GetBoolFn,
        set_is_channel_up_enabled: SetBoolFn,
        get_is_channel_down_enabled: GetBoolFn,
        set_is_channel_down_enabled: SetBoolFn,
        add_button_pressed: AddHandlerFn,
        remove_button_pressed: RemoveHandlerFn,
        add_property_changed: AddHandlerFn,
        remove_property_changed: RemoveHandlerFn,
    }

    /// ISystemMediaTransportControls2, in SDK declaration order.
    #[repr(C)]
    struct Smtc2Vtbl {
        base: IInspectableVtbl,
        get_auto_repeat_mode: GetI32Fn,
        set_auto_repeat_mode: SetI32Fn,
        get_shuffle_enabled: GetBoolFn,
        set_shuffle_enabled: SetBoolFn,
        get_playback_rate: unsafe extern "system" fn(*mut c_void, *mut f64) -> HResult,
        set_playback_rate: unsafe extern "system" fn(*mut c_void, f64) -> HResult,
        update_timeline_properties: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HResult,
        add_position_change_requested: AddHandlerFn,
        remove_position_change_requested: RemoveHandlerFn,
        add_rate_change_requested: AddHandlerFn,
        remove_rate_change_requested: RemoveHandlerFn,
        add_shuffle_change_requested: AddHandlerFn,
        remove_shuffle_change_requested: RemoveHandlerFn,
        add_repeat_change_requested: AddHandlerFn,
        remove_repeat_change_requested: RemoveHandlerFn,
    }

    /// ISystemMediaTransportControlsDisplayUpdater.
    #[repr(C)]
    struct DisplayUpdaterVtbl {
        base: IInspectableVtbl,
        get_type: GetI32Fn,
        set_type: SetI32Fn,
        get_app_media_id: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult,
        set_app_media_id: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HResult,
        get_thumbnail: GetObjectFn,
        set_thumbnail: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HResult,
        get_music_properties: GetObjectFn,
        get_video_properties: GetObjectFn,
        get_image_properties: GetObjectFn,
        copy_from_file_async:
            unsafe extern "system" fn(*mut c_void, i32, *mut c_void, *mut *mut c_void) -> HResult,
        clear_all: unsafe extern "system" fn(*mut c_void) -> HResult,
        update: unsafe extern "system" fn(*mut c_void) -> HResult,
    }

    type GetStringFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult;
    type SetStringFn = unsafe extern "system" fn(*mut c_void, *mut c_void) -> HResult;

    /// IMusicDisplayProperties (Title/AlbumArtist/Artist).
    #[repr(C)]
    struct MusicPropsVtbl {
        base: IInspectableVtbl,
        get_title: GetStringFn,
        set_title: SetStringFn,
        get_album_artist: GetStringFn,
        set_album_artist: SetStringFn,
        get_artist: GetStringFn,
        set_artist: SetStringFn,
    }

    /// IMusicDisplayProperties2 (AlbumTitle/TrackNumber/Genres).
    #[repr(C)]
    struct MusicProps2Vtbl {
        base: IInspectableVtbl,
        get_album_title: GetStringFn,
        set_album_title: SetStringFn,
        get_track_number: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult,
        set_track_number: unsafe extern "system" fn(*mut c_void, u32) -> HResult,
        get_genres: GetObjectFn,
    }

    type GetTimeSpanFn = unsafe extern "system" fn(*mut c_void, *mut i64) -> HResult;
    type SetTimeSpanFn = unsafe extern "system" fn(*mut c_void, i64) -> HResult;

    /// ISystemMediaTransportControlsTimelineProperties.
    #[repr(C)]
    struct TimelineVtbl {
        base: IInspectableVtbl,
        get_start_time: GetTimeSpanFn,
        set_start_time: SetTimeSpanFn,
        get_end_time: GetTimeSpanFn,
        set_end_time: SetTimeSpanFn,
        get_min_seek_time: GetTimeSpanFn,
        set_min_seek_time: SetTimeSpanFn,
        get_max_seek_time: GetTimeSpanFn,
        set_max_seek_time: SetTimeSpanFn,
        get_position: GetTimeSpanFn,
        set_position: SetTimeSpanFn,
    }

    /// Event-args interfaces all have exactly one getter after
    /// IInspectable; only its result type differs per event, and the
    /// handler reads it through the matching typed alias below.
    #[repr(C)]
    struct EventArgsVtbl<T> {
        base: IInspectableVtbl,
        get_value: unsafe extern "system" fn(*mut c_void, *mut T) -> HResult,
    }

    // --- combase.dll, loaded dynamically (absent on Windows 7) ---

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    struct Combase {
        module: *mut c_void,
        ro_initialize: unsafe extern "system" fn(u32) -> HResult,
        ro_get_activation_factory:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult,
        ro_activate_instance: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult,
        windows_create_string:
            unsafe extern "system" fn(*const u16, u32, *mut *mut c_void) -> HResult,
        windows_delete_string: unsafe extern "system" fn(*mut c_void) -> HResult,
    }

    impl Combase {
        fn load() -> Option<Self> {
            let name: Vec<u16> = "combase.dll\0".encode_utf16().collect();
            // SAFETY: NUL-terminated wide string; a missing DLL
            // (Windows 7) returns null and we stay inactive.
            let module = unsafe { LoadLibraryW(name.as_ptr()) };
            if module.is_null() {
                return None;
            }
            // SAFETY: each name is a NUL-terminated ASCII export of
            // combase.dll; null (older Windows) aborts the load.
            unsafe {
                macro_rules! proc {
                    ($name:literal, $ty:ty) => {{
                        let ptr = GetProcAddress(module, concat!($name, "\0").as_ptr());
                        if ptr.is_null() {
                            FreeLibrary(module);
                            return None;
                        }
                        std::mem::transmute::<*mut c_void, $ty>(ptr)
                    }};
                }
                Some(Combase {
                    module,
                    ro_initialize: proc!("RoInitialize", unsafe extern "system" fn(u32) -> HResult),
                    ro_get_activation_factory: proc!(
                        "RoGetActivationFactory",
                        unsafe extern "system" fn(
                            *mut c_void,
                            *const Guid,
                            *mut *mut c_void,
                        ) -> HResult
                    ),
                    ro_activate_instance: proc!(
                        "RoActivateInstance",
                        unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult
                    ),
                    windows_create_string: proc!(
                        "WindowsCreateString",
                        unsafe extern "system" fn(*const u16, u32, *mut *mut c_void) -> HResult
                    ),
                    windows_delete_string: proc!(
                        "WindowsDeleteString",
                        unsafe extern "system" fn(*mut c_void) -> HResult
                    ),
                })
            }
        }

        /// Create an HSTRING; caller deletes with `delete_string`.
        /// Empty input yields a null HSTRING, which WinRT treats as
        /// the empty string.
        fn create_string(&self, text: &str) -> *mut c_void {
            if text.is_empty() {
                return std::ptr::null_mut();
            }
            let wide: Vec<u16> = text.encode_utf16().collect();
            let mut hstring = std::ptr::null_mut();
            // SAFETY: wide buffer + explicit length; out-param valid.
            let hr = unsafe {
                (self.windows_create_string)(wide.as_ptr(), wide.len() as u32, &mut hstring)
            };
            if hr == S_OK {
                hstring
            } else {
                std::ptr::null_mut()
            }
        }

        fn delete_string(&self, hstring: *mut c_void) {
            if !hstring.is_null() {
                // SAFETY: hstring came from create_string above.
                unsafe { (self.windows_delete_string)(hstring) };
            }
        }

        /// Set a WinRT string property through its setter.
        ///
        /// # Safety
        /// `object`/`setter` must be a live interface pointer and
        /// its string setter from the matching vtable.
        unsafe fn set_string_property(&self, object: *mut c_void, setter: SetStringFn, text: &str) {
            let hstring = self.create_string(text);
            setter(object, hstring);
            self.delete_string(hstring);
        }
    }

    impl Drop for Combase {
        fn drop(&mut self) {
            // SAFETY: module came from LoadLibraryW; all COM objects
            // obtained through it are released before this (field
            // order in WindowsSession guarantees it).
            unsafe { FreeLibrary(self.module) };
        }
    }

    // --- COM pointer helpers ---

    /// Vtable pointer of a COM object.
    ///
    /// # Safety
    /// `object` must be a live COM interface pointer whose vtable
    /// layout is `V`.
    unsafe fn vtbl<V>(object: *mut c_void) -> *const V {
        *(object as *const *const V)
    }

    /// Release a COM reference (null-safe).
    ///
    /// # Safety
    /// `object` must be null or a reference owned by the caller.
    unsafe fn release(object: *mut c_void) {
        if !object.is_null() {
            let vtbl = vtbl::<IUnknownVtbl>(object);
            ((*vtbl).release)(object);
        }
    }

    /// QueryInterface; returns null on failure.
    ///
    /// # Safety
    /// `object` must be a live COM interface pointer.
    unsafe fn query_interface(object: *mut c_void, iid: &Guid) -> *mut c_void {
        let mut result = std::ptr::null_mut();
        let vtbl = vtbl::<IUnknownVtbl>(object);
        let hr = ((*vtbl).query_interface)(object, iid, &mut result);
        if hr == S_OK {
            result
        } else {
            std::ptr::null_mut()
        }
    }

    // --- Event handler COM object (one per SMTC event) ---

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum HandlerKind {
        Button,
        Position,
        Shuffle,
        Repeat,
    }

    #[repr(C)]
    struct HandlerVtbl {
        base: IUnknownVtbl,
        invoke: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HResult,
    }

    #[repr(C)]
    struct Handler {
        vtbl: *const HandlerVtbl,
        refcount: AtomicU32,
        kind: HandlerKind,
        iid: Guid,
        sink: CommandSink,
    }

    // The handler is invoked on WinRT threads; its only shared state
    // is the atomic refcount and the thread-safe command sink.
    unsafe impl Send for Handler {}
    unsafe impl Sync for Handler {}

    static HANDLER_VTBL: HandlerVtbl = HandlerVtbl {
        base: IUnknownVtbl {
            query_interface: handler_query_interface,
            add_ref: handler_add_ref,
            release: handler_release,
        },
        invoke: handler_invoke,
    };

    unsafe extern "system" fn handler_query_interface(
        this: *mut c_void,
        iid: *const Guid,
        interface: *mut *mut c_void,
    ) -> HResult {
        if iid.is_null() || interface.is_null() {
            return E_POINTER;
        }
        let handler = &*(this as *const Handler);
        if *iid == handler.iid || *iid == IID_IUNKNOWN || *iid == IID_IAGILE_OBJECT {
            // IAgileObject marks the handler as callable from any
            // apartment, which is true: Invoke only queues a command.
            *interface = this;
            handler_add_ref(this);
            S_OK
        } else {
            *interface = std::ptr::null_mut();
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn handler_add_ref(this: *mut c_void) -> u32 {
        let handler = &*(this as *const Handler);
        handler.refcount.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn handler_release(this: *mut c_void) -> u32 {
        let handler = &*(this as *const Handler);
        let remaining = handler.refcount.fetch_sub(1, Ordering::AcqRel) - 1;
        if remaining == 0 {
            drop(Box::from_raw(this as *mut Handler));
        }
        remaining
    }

    unsafe extern "system" fn handler_invoke(
        this: *mut c_void,
        _sender: *mut c_void,
        args: *mut c_void,
    ) -> HResult {
        if this.is_null() || args.is_null() {
            return E_POINTER;
        }
        let handler = &*(this as *const Handler);
        // args is the event-args interface; its single getter sits
        // right after IInspectable in every case (see EventArgsVtbl).
        let command = match handler.kind {
            HandlerKind::Button => {
                let mut button = -1i32;
                let v = vtbl::<EventArgsVtbl<i32>>(args);
                if ((*v).get_value)(args, &mut button) == S_OK {
                    smtc_button_command(button)
                } else {
                    None
                }
            }
            HandlerKind::Position => {
                let mut ticks = 0i64;
                let v = vtbl::<EventArgsVtbl<i64>>(args);
                if ((*v).get_value)(args, &mut ticks) == S_OK {
                    Some(MediaCommand::SeekTo(ticks.max(0) as f64 / 10_000_000.0))
                } else {
                    None
                }
            }
            HandlerKind::Shuffle => {
                let mut enabled = false;
                let v = vtbl::<EventArgsVtbl<bool>>(args);
                if ((*v).get_value)(args, &mut enabled) == S_OK {
                    Some(MediaCommand::SetShuffle(enabled))
                } else {
                    None
                }
            }
            HandlerKind::Repeat => {
                let mut mode = 0i32;
                let v = vtbl::<EventArgsVtbl<i32>>(args);
                if ((*v).get_value)(args, &mut mode) == S_OK {
                    // AutoRepeatMode: None=0, Track=1, List=2. List
                    // maps to repeat-one (Samava has no repeat-all);
                    // publish() reports Track back to the OS. An
                    // out-of-range mode is ignored, not repeat-on.
                    smtc_repeat(mode).map(MediaCommand::SetRepeat)
                } else {
                    None
                }
            }
        };
        if let Some(command) = command {
            handler.sink.send(command);
        }
        S_OK
    }

    fn make_handler(kind: HandlerKind, iid: Guid, sink: CommandSink) -> *mut c_void {
        Box::into_raw(Box::new(Handler {
            vtbl: &HANDLER_VTBL,
            refcount: AtomicU32::new(1),
            kind,
            iid,
            sink,
        })) as *mut c_void
    }

    // --- Session ---

    pub struct Platform {
        inner: Option<WindowsSession>,
    }

    struct WindowsSession {
        // Field order matters for Drop: handlers/controls (released
        // in our Drop impl) must go before combase is unloaded.
        controls: *mut c_void,
        controls2: *mut c_void,
        /// (handler object, registration token, which remove fn)
        registrations: Vec<Registration>,
        combase: Combase,
        /// Last timeline refresh, to throttle position updates
        /// (SMTC extrapolates between them while playing).
        last_timeline_at: Instant,
    }

    struct Registration {
        handler: *mut c_void,
        token: i64,
        /// Index into the remove functions: 0=button (SMTC),
        /// 1=position, 2=shuffle, 3=repeat (SMTC2).
        which: u8,
    }

    impl Platform {
        pub fn new(tx: SyncSender<MediaCommand>, wake: WakeFn, hwnd: Option<isize>) -> Self {
            Platform {
                inner: hwnd.and_then(|hwnd| WindowsSession::start(CommandSink { tx, wake }, hwnd)),
            }
        }

        pub fn is_active(&self) -> bool {
            self.inner.is_some()
        }

        pub fn publish(
            &mut self,
            prev: Option<&MediaState>,
            next: &MediaState,
            seeked: bool,
            _elapsed_secs: f64,
        ) {
            if let Some(session) = &mut self.inner {
                session.publish(prev, next, seeked);
            }
        }

        pub fn shutdown(&mut self) {
            // Drop unregisters handlers and disables the controls.
            self.inner = None;
        }
    }

    impl WindowsSession {
        fn start(sink: CommandSink, hwnd: isize) -> Option<Self> {
            let combase = Combase::load()?;
            // SAFETY: combase exports resolved above. RO_INIT_
            // SINGLETHREADED = 0: this is the UI thread, and flipping
            // it to an MTA could upset the shell file dialog (rfd),
            // which wants an STA. If something already initialized
            // COM differently, RoInitialize reports
            // RPC_E_CHANGED_MODE and SMTC works from either apartment
            // (the handler only queues a command + repaint).
            let hr = unsafe { (combase.ro_initialize)(0) };
            if hr != S_OK && hr != RPC_E_CHANGED_MODE {
                return None;
            }
            let class_id = combase.create_string("Windows.Media.SystemMediaTransportControls");
            let mut interop = std::ptr::null_mut();
            // SAFETY: class id HSTRING + interop IID; out-param valid.
            let hr = unsafe {
                (combase.ro_get_activation_factory)(class_id, &IID_SMTC_INTEROP, &mut interop)
            };
            combase.delete_string(class_id);
            if hr != S_OK || interop.is_null() {
                return None;
            }
            let mut controls = std::ptr::null_mut();
            // SAFETY: interop is the factory object just obtained;
            // hwnd is our own window handle from eframe/winit.
            let hr = unsafe {
                let v = vtbl::<InteropVtbl>(interop);
                ((*v).get_for_window)(interop, hwnd, &IID_SMTC, &mut controls)
            };
            // SAFETY: interop reference is ours.
            unsafe { release(interop) };
            if hr != S_OK || controls.is_null() {
                return None;
            }
            // SMTC2 is Windows 10+; null on 8.1 is fine.
            // SAFETY: controls is a live SMTC interface.
            let controls2 = unsafe { query_interface(controls, &IID_SMTC2) };

            let mut session = WindowsSession {
                controls,
                controls2,
                registrations: Vec::new(),
                combase,
                last_timeline_at: Instant::now(),
            };
            session.register_handlers(&sink);
            Some(session)
        }

        fn register_handlers(&mut self, sink: &CommandSink) {
            // SAFETY: controls/controls2 are live interfaces; each
            // handler is a fresh COM object whose initial reference
            // we keep in `registrations` until shutdown.
            unsafe {
                let v = vtbl::<SmtcVtbl>(self.controls);
                self.add_handler(
                    HandlerKind::Button,
                    IID_HANDLER_BUTTON,
                    sink,
                    (*v).add_button_pressed,
                    self.controls,
                    0,
                );
                if !self.controls2.is_null() {
                    let v2 = vtbl::<Smtc2Vtbl>(self.controls2);
                    self.add_handler(
                        HandlerKind::Position,
                        IID_HANDLER_POSITION,
                        sink,
                        (*v2).add_position_change_requested,
                        self.controls2,
                        1,
                    );
                    self.add_handler(
                        HandlerKind::Shuffle,
                        IID_HANDLER_SHUFFLE,
                        sink,
                        (*v2).add_shuffle_change_requested,
                        self.controls2,
                        2,
                    );
                    self.add_handler(
                        HandlerKind::Repeat,
                        IID_HANDLER_REPEAT,
                        sink,
                        (*v2).add_repeat_change_requested,
                        self.controls2,
                        3,
                    );
                }
            }
        }

        /// # Safety
        /// `add` must be the add-event method of `object`'s vtable.
        unsafe fn add_handler(
            &mut self,
            kind: HandlerKind,
            iid: Guid,
            sink: &CommandSink,
            add: AddHandlerFn,
            object: *mut c_void,
            which: u8,
        ) {
            let handler = make_handler(kind, iid, sink.clone());
            let mut token = 0i64;
            if add(object, handler, &mut token) == S_OK {
                self.registrations.push(Registration {
                    handler,
                    token,
                    which,
                });
            } else {
                release(handler);
            }
        }

        fn publish(&mut self, prev: Option<&MediaState>, next: &MediaState, seeked: bool) {
            // SAFETY: controls is live for the session's lifetime;
            // every call below is a vtable method of the interface
            // the pointer was obtained as.
            unsafe {
                let v = vtbl::<SmtcVtbl>(self.controls);
                let first = prev.is_none();
                let changed =
                    |f: &dyn Fn(&MediaState) -> bool| first || prev.map(f) != Some(f(next));

                if first || prev.map(|p| p.status) != Some(next.status) {
                    ((*v).set_playback_status)(self.controls, next.status.smtc());
                }
                // The session only exists in the OS UI while enabled;
                // with nothing loaded there is nothing to control.
                if changed(&|s| s.has_track() || s.can_play) {
                    ((*v).set_is_enabled)(self.controls, next.has_track() || next.can_play);
                }
                if changed(&|s| s.can_play) {
                    ((*v).set_is_play_enabled)(self.controls, next.can_play);
                }
                if changed(&|s| s.can_pause) {
                    ((*v).set_is_pause_enabled)(self.controls, next.can_pause);
                }
                if changed(&|s| s.has_track()) {
                    ((*v).set_is_stop_enabled)(self.controls, next.has_track());
                }
                if changed(&|s| s.can_next) {
                    ((*v).set_is_next_enabled)(self.controls, next.can_next);
                }
                if changed(&|s| s.can_previous) {
                    ((*v).set_is_previous_enabled)(self.controls, next.can_previous);
                }
                if changed(&|s| s.can_seek) {
                    ((*v).set_is_fast_forward_enabled)(self.controls, next.can_seek);
                    ((*v).set_is_rewind_enabled)(self.controls, next.can_seek);
                }
                if first
                    || prev.map(|p| (&p.track_key, &p.title, &p.artist, &p.album))
                        != Some((&next.track_key, &next.title, &next.artist, &next.album))
                {
                    self.update_display(next);
                }
                if !self.controls2.is_null() {
                    let v2 = vtbl::<Smtc2Vtbl>(self.controls2);
                    if changed(&|s| s.shuffle) {
                        ((*v2).set_shuffle_enabled)(self.controls2, next.shuffle);
                    }
                    if changed(&|s| s.repeat) {
                        // AutoRepeatMode Track=1 / None=0.
                        ((*v2).set_auto_repeat_mode)(
                            self.controls2,
                            if next.repeat { 1 } else { 0 },
                        );
                    }
                    // Timeline: refresh on track/status/duration
                    // change and on seeks; while playing, SMTC
                    // extrapolates, so a 10 s heartbeat is plenty.
                    let timeline_stale = self.last_timeline_at.elapsed().as_secs() >= 10
                        && next.status == PlaybackStatus::Playing;
                    if seeked
                        || timeline_stale
                        || first
                        || prev.map(|p| (&p.track_key, p.status, p.duration_secs))
                            != Some((&next.track_key, next.status, next.duration_secs))
                    {
                        self.update_timeline(next);
                        self.last_timeline_at = Instant::now();
                    }
                }
            }
        }

        /// # Safety
        /// Caller guarantees the session's COM pointers are live.
        unsafe fn update_display(&self, state: &MediaState) {
            let v = vtbl::<SmtcVtbl>(self.controls);
            let mut updater = std::ptr::null_mut();
            if ((*v).get_display_updater)(self.controls, &mut updater) != S_OK || updater.is_null()
            {
                return;
            }
            let uv = vtbl::<DisplayUpdaterVtbl>(updater);
            if !state.has_track() {
                ((*uv).clear_all)(updater);
                ((*uv).update)(updater);
                release(updater);
                return;
            }
            // MediaPlaybackType::Music = 1. No thumbnail: cover art
            // is embedded bytes, and SMTC wants a
            // RandomAccessStreamReference; building one from memory
            // needs several more WinRT activations (documented).
            ((*uv).set_type)(updater, 1);
            let mut music = std::ptr::null_mut();
            if ((*uv).get_music_properties)(updater, &mut music) == S_OK && !music.is_null() {
                let mv = vtbl::<MusicPropsVtbl>(music);
                self.combase
                    .set_string_property(music, (*mv).set_title, &state.title);
                self.combase
                    .set_string_property(music, (*mv).set_artist, &state.artist);
                // AlbumTitle lives on IMusicDisplayProperties2.
                let music2 = query_interface(music, &IID_MUSIC_PROPS2);
                if !music2.is_null() {
                    let mv2 = vtbl::<MusicProps2Vtbl>(music2);
                    self.combase
                        .set_string_property(music2, (*mv2).set_album_title, &state.album);
                    release(music2);
                }
                release(music);
            }
            ((*uv).update)(updater);
            release(updater);
        }

        /// # Safety
        /// Caller guarantees controls2 is live and non-null.
        unsafe fn update_timeline(&self, state: &MediaState) {
            if state.duration_secs <= 0.0 {
                // Unknown duration: leave the previous timeline; a
                // zero-length one renders as a broken seek bar.
                return;
            }
            let class_id = self
                .combase
                .create_string("Windows.Media.SystemMediaTransportControlsTimelineProperties");
            let mut instance = std::ptr::null_mut();
            let hr = (self.combase.ro_activate_instance)(class_id, &mut instance);
            self.combase.delete_string(class_id);
            if hr != S_OK || instance.is_null() {
                return;
            }
            let timeline = query_interface(instance, &IID_TIMELINE);
            release(instance);
            if timeline.is_null() {
                return;
            }
            let tv = vtbl::<TimelineVtbl>(timeline);
            let end = timespan_ticks(state.duration_secs);
            let position = timespan_ticks(state.position_secs).min(end);
            ((*tv).set_start_time)(timeline, 0);
            ((*tv).set_end_time)(timeline, end);
            ((*tv).set_min_seek_time)(timeline, 0);
            ((*tv).set_max_seek_time)(timeline, end);
            ((*tv).set_position)(timeline, position);
            let v2 = vtbl::<Smtc2Vtbl>(self.controls2);
            ((*v2).update_timeline_properties)(self.controls2, timeline);
            release(timeline);
        }
    }

    impl Drop for WindowsSession {
        fn drop(&mut self) {
            // SAFETY: all pointers are ours and still live; handlers
            // are unregistered before their references are dropped,
            // and combase (a later field) unloads after this runs.
            unsafe {
                for registration in self.registrations.drain(..) {
                    match registration.which {
                        0 => {
                            let v = vtbl::<SmtcVtbl>(self.controls);
                            ((*v).remove_button_pressed)(self.controls, registration.token);
                        }
                        1..=3 if !self.controls2.is_null() => {
                            let v2 = vtbl::<Smtc2Vtbl>(self.controls2);
                            let remove = match registration.which {
                                1 => (*v2).remove_position_change_requested,
                                2 => (*v2).remove_shuffle_change_requested,
                                _ => (*v2).remove_repeat_change_requested,
                            };
                            remove(self.controls2, registration.token);
                        }
                        _ => {}
                    }
                    release(registration.handler);
                }
                if !self.controls.is_null() {
                    let v = vtbl::<SmtcVtbl>(self.controls);
                    ((*v).set_is_enabled)(self.controls, false);
                    ((*v).set_playback_status)(self.controls, PlaybackStatus::Stopped.smtc());
                }
                release(self.controls2);
                release(self.controls);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// macOS / other: inactive stub. MPRemoteCommandCenter + MPNowPlayingInfoCenter
// would need Objective-C runtime FFI (objc_msgSend) and linking
// MediaPlayer.framework; feasible but untestable here and out of this
// pass's scope. Keyboard shortcuts still work in-app.
// ---------------------------------------------------------------------------
#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use super::*;

    pub struct Platform;

    impl Platform {
        pub fn new(_tx: SyncSender<MediaCommand>, _wake: WakeFn, _hwnd: Option<isize>) -> Self {
            Platform
        }

        pub fn is_active(&self) -> bool {
            false
        }

        pub fn publish(
            &mut self,
            _prev: Option<&MediaState>,
            _next: &MediaState,
            _seeked: bool,
            _elapsed_secs: f64,
        ) {
        }

        pub fn shutdown(&mut self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> MediaState {
        MediaState {
            track_key: "/music/a.mp3".to_string(),
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            status: PlaybackStatus::Playing,
            position_secs: 30.0,
            duration_secs: 200.0,
            can_play: true,
            can_pause: true,
            can_next: true,
            can_previous: true,
            can_seek: true,
            volume: 0.8,
            shuffle: false,
            repeat: false,
        }
    }

    #[test]
    fn status_mappings_match_os_enums() {
        assert_eq!(PlaybackStatus::Playing.mpris(), "Playing");
        assert_eq!(PlaybackStatus::Paused.mpris(), "Paused");
        assert_eq!(PlaybackStatus::Stopped.mpris(), "Stopped");
        // WinRT MediaPlaybackStatus: Stopped=2, Playing=3, Paused=4.
        assert_eq!(PlaybackStatus::Stopped.smtc(), 2);
        assert_eq!(PlaybackStatus::Playing.smtc(), 3);
        assert_eq!(PlaybackStatus::Paused.smtc(), 4);
    }

    #[test]
    fn same_except_position_ignores_only_position() {
        let a = state();
        let mut b = a.clone();
        b.position_secs += 12.0;
        assert!(a.same_except_position(&b));
        b.title = "Other".to_string();
        assert!(!a.same_except_position(&b));
        let mut c = a.clone();
        c.volume = 0.5;
        assert!(!a.same_except_position(&c));
    }

    #[test]
    fn smtc_buttons_map_to_commands() {
        assert_eq!(smtc_button_command(0), Some(MediaCommand::Play));
        assert_eq!(smtc_button_command(1), Some(MediaCommand::Pause));
        assert_eq!(smtc_button_command(2), Some(MediaCommand::Stop));
        assert_eq!(smtc_button_command(4), Some(MediaCommand::SeekBy(10.0)));
        assert_eq!(smtc_button_command(5), Some(MediaCommand::SeekBy(-10.0)));
        assert_eq!(smtc_button_command(6), Some(MediaCommand::Next));
        assert_eq!(smtc_button_command(7), Some(MediaCommand::Previous));
        // Record / channel buttons are never enabled.
        assert_eq!(smtc_button_command(3), None);
        assert_eq!(smtc_button_command(8), None);
        assert_eq!(smtc_button_command(-1), None);
    }

    #[test]
    fn time_conversions_clamp_garbage() {
        assert_eq!(micros(1.5), 1_500_000);
        assert_eq!(micros(0.0), 0);
        assert_eq!(micros(-3.0), 0);
        assert_eq!(micros(f64::NAN), 0);
        assert_eq!(micros(f64::INFINITY), 0);
        assert_eq!(timespan_ticks(1.5), 15_000_000);
        assert_eq!(timespan_ticks(f64::NAN), 0);
        assert_eq!(timespan_ticks(-1.0), 0);
    }

    #[test]
    fn track_object_path_is_stable_and_hides_path() {
        assert_eq!(
            track_object_path(""),
            "/org/mpris/MediaPlayer2/TrackList/NoTrack"
        );
        let a = track_object_path("/music/secret song.mp3");
        assert_eq!(a, track_object_path("/music/secret song.mp3"));
        assert_ne!(a, track_object_path("/music/other.mp3"));
        assert!(a.starts_with("/org/mpris/MediaPlayer2/Track/t"));
        assert!(!a.contains("secret"));
        // D-Bus object path elements: [A-Za-z0-9_], non-empty.
        assert!(a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '/' || c == '_'));
    }

    #[test]
    fn seek_detection_ignores_playback_drift_and_track_changes() {
        let prev = state();
        // 2 s of wall time, position advanced 2 s: no seek.
        let mut next = prev.clone();
        next.position_secs = 32.0;
        assert!(!seek_detected(&prev, 2.0, &next));
        // Jump forward 60 s in 2 s of wall time: seek.
        next.position_secs = 90.0;
        assert!(seek_detected(&prev, 2.0, &next));
        // Paused: any real jump is a seek, drift is not expected.
        let mut paused = prev.clone();
        paused.status = PlaybackStatus::Paused;
        let mut next = paused.clone();
        next.position_secs = 30.4;
        assert!(!seek_detected(&paused, 5.0, &next));
        next.position_secs = 0.0;
        assert!(seek_detected(&paused, 5.0, &next));
        // Track change resetting position is not a seek.
        let mut next = prev.clone();
        next.track_key = "/music/b.mp3".to_string();
        next.position_secs = 0.0;
        assert!(!seek_detected(&prev, 0.1, &next));
    }

    #[test]
    fn changed_properties_cover_displayed_fields_only() {
        let prev = state();
        // Position drift alone signals nothing.
        let mut next = prev.clone();
        next.position_secs = 31.0;
        assert!(changed_mpris_properties(Some(&prev), &next).is_empty());
        // Status + metadata + volume changes are reported.
        next.status = PlaybackStatus::Paused;
        next.title = "Other".to_string();
        next.volume = 0.5;
        let changed = changed_mpris_properties(Some(&prev), &next);
        assert!(changed.contains(&"PlaybackStatus"));
        assert!(changed.contains(&"Metadata"));
        assert!(changed.contains(&"Volume"));
        assert!(!changed.contains(&"Shuffle"));
        // First publish reports everything.
        assert_eq!(changed_mpris_properties(None, &next).len(), 10);
    }

    #[test]
    fn divergent_setter_mutations_are_reconciled() {
        // A setter mutated the shared snapshot but the UI state
        // never adopted it (dropped command / rounded volume):
        // publish must signal the correction back to `next`.
        let next = state();
        let mut shared = next.clone();
        shared.volume = 0.333;
        shared.shuffle = true;
        shared.repeat = true;
        assert_eq!(
            mpris_divergent_properties(&shared, &next),
            vec!["LoopStatus", "Shuffle", "Volume"]
        );
        assert!(mpris_divergent_properties(&next, &next).is_empty());
    }

    #[test]
    fn loop_status_is_track_or_none() {
        let mut s = state();
        assert_eq!(s.loop_status(), "None");
        s.repeat = true;
        assert_eq!(s.loop_status(), "Track");
    }
    #[test]
    fn loop_status_and_smtc_repeat_reject_unknown_values() {
        assert_eq!(parse_loop_status("None"), Some(false));
        assert_eq!(parse_loop_status("Track"), Some(true));
        assert_eq!(parse_loop_status("Playlist"), Some(true));
        assert_eq!(parse_loop_status("Bogus"), None);
        assert_eq!(parse_loop_status(""), None);
        assert_eq!(parse_loop_status("none"), None);
        assert_eq!(smtc_repeat(0), Some(false));
        assert_eq!(smtc_repeat(1), Some(true));
        assert_eq!(smtc_repeat(2), Some(true));
        assert_eq!(smtc_repeat(3), None);
        assert_eq!(smtc_repeat(-1), None);
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn command_sink_drops_excess_instead_of_blocking_or_queueing() {
        // A flooding local client (MPRIS is callable by any
        // session-bus process) must not grow the queue without
        // bound or block the platform thread: excess commands
        // are dropped, queued ones keep their order, and the UI
        // is woken once per queued command only.
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (tx, rx) = sync_channel::<MediaCommand>(2);
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = wakes.clone();
        let sink = CommandSink {
            tx,
            wake: Arc::new(move || {
                wake_count.fetch_add(1, Ordering::SeqCst);
            }),
        };
        sink.send(MediaCommand::Next);
        sink.send(MediaCommand::Previous);
        sink.send(MediaCommand::Play); // dropped: queue full
        sink.send(MediaCommand::Pause); // dropped: queue full
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
        assert_eq!(rx.try_recv().ok(), Some(MediaCommand::Next));
        assert_eq!(rx.try_recv().ok(), Some(MediaCommand::Previous));
        assert!(rx.try_recv().is_err());
        // After the UI drains, commands flow again.
        sink.send(MediaCommand::Play);
        assert_eq!(rx.try_recv().ok(), Some(MediaCommand::Play));
    }
}

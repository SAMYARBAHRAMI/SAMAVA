//! Single-instance behaviour for the desktop builds: a second launch
//! (file-manager "Open With", `Samava song.mp3` in a terminal, double
//! clicking the icon again) forwards its paths to the already running
//! Samava, which raises its window and plays them, and then exits.
//! Without this, every double-clicked song spawned another window and
//! the instances fought over `settings.json` (last writer won).
//!
//! Design (zero new dependencies, same code on Linux/macOS/Windows,
//! including the Windows 7/8 legacy build — only APIs that predate
//! Windows 7 are used, and nothing newer than Rust 1.77):
//!
//! * The primary instance binds a loopback TCP listener on an
//!   ephemeral port and publishes `instance*.lock` next to the other
//!   per-user state (the XDG runtime dir on Linux when available,
//!   else the settings directory). The file holds the port and a
//!   random 128-bit token and is created with `create_new`, which is
//!   the atomic claim: exactly one process wins it. On Unix the file
//!   is mode 0600; on Windows it lives under `%APPDATA%`, whose
//!   per-user ACL is the equivalent gate. The token means another
//!   local user who can reach the loopback port still cannot make
//!   Samava play arbitrary files: they would have to read the token
//!   file first, which only this user can.
//! * A secondary launch reads the file, connects, and sends one
//!   length-prefixed request (raw `OsStr` bytes on Unix, UTF-16LE on
//!   Windows, so unicode and non-UTF-8 names survive verbatim). It
//!   exits only after the primary acknowledges `OK`, i.e. after the
//!   paths are queued for the UI thread — an open request is never
//!   dropped silently. An empty path list is a plain "raise window".
//! * Stale recovery: if the file's port refuses the connection, the
//!   token does not match the answering server, or the file is
//!   corrupt, the previous primary is gone (crash / kill / power
//!   loss left the file behind). The secondary removes the file —
//!   only if its contents are still exactly what it read, so it can
//!   never delete a successor's claim — and retries the claim. A
//!   file from a newer protocol version is never stolen; that launch
//!   simply runs as its own instance.
//! * Fail-open everywhere: if anything about the mechanism fails
//!   (no writable state dir, loopback blocked, queue full, too many
//!   paths to forward), the launch runs as a normal extra instance
//!   exactly as Samava did before this module existed. Single
//!   instance is a convenience, never a reason a song does not play.
//!
//! Known limits, deliberately accepted:
//! * The claim is the lock file, not an OS file lock (`File::try_lock`
//!   needs Rust 1.89; the legacy build is pinned to 1.77). Two
//!   secondaries racing to recover the same stale file have a
//!   microscopic window (between re-reading the file and removing it)
//!   where one can remove the other's fresh claim; the consequence is
//!   two windows for that launch, never a crash or a lost request,
//!   and the next launch forwards to whichever claim survived.
//! * Inside Flatpak without `--share=network` each launch has its own
//!   network namespace, so the forwarded connection cannot reach the
//!   primary; the stale-recovery path then makes the new launch its
//!   own instance (today's behaviour). Native/AppImage/Windows/macOS
//!   installs share loopback and get true single-instance.
//! * Raising the window is best-effort (`ViewportCommand::Focus` +
//!   un-minimise): Wayland compositors may only flash the taskbar
//!   entry instead of stealing focus, which is the compositor's
//!   policy, not something an app may override.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Paths forwarded from a secondary launch (already absolute; the
/// secondary resolves them against its own working directory).
pub struct ForwardedOpen {
    pub paths: Vec<PathBuf>,
}

/// Slot the UI fills with a repaint callback once the egui context
/// exists, so a forwarded open is drained immediately even while the
/// primary is paused/idle and would otherwise not draw a frame.
pub type WakeSlot = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

/// The primary instance: hold this for the process lifetime. Dropping
/// it removes the lock file (only if it still holds our token, so a
/// successor's claim is never deleted).
pub struct Instance {
    pub forwarded: Receiver<ForwardedOpen>,
    pub wake: WakeSlot,
    lock_path: PathBuf,
    token: String,
}

impl Drop for Instance {
    fn drop(&mut self) {
        // Bounded: a lock path replaced by a huge file/FIFO must not
        // OOM or hang process exit (see read_bounded).
        if let Some(contents) = read_bounded(&self.lock_path, MAX_LOCK_BYTES) {
            if parse_lock_file(&contents)
                .map(|info| info.token == self.token)
                .unwrap_or(false)
            {
                let _ = std::fs::remove_file(&self.lock_path);
            }
        }
    }
}

pub enum Outcome {
    /// We are the primary; run the app and drain `forwarded`.
    Primary(Instance),
    /// A running instance accepted the paths; exit successfully.
    Forwarded,
    /// Single-instance unavailable/failed; run as a normal instance.
    Unavailable,
}

const LOCK_MAGIC: &str = "samava-instance-v1";
const MAX_LOCK_BYTES: u64 = 4096;
const MAX_FORWARDED_PATHS: usize = 4096;
/// 64 KiB covers a maximal Windows long path (32k UTF-16 units).
const MAX_PATH_BYTES: usize = 64 * 1024;
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 256;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
const IO_TIMEOUT: Duration = Duration::from_secs(3);
/// Bounded so a stuck/dead UI makes secondaries fail open instead of
/// piling up unbounded queued opens.
const FORWARD_QUEUE: usize = 64;
const MAX_CONCURRENT_CONNECTIONS: usize = 8;

/// Entry point: claim primary, forward to the running instance, or
/// fail open. `paths` must already be absolute (see main.rs).
pub fn acquire(paths: &[PathBuf]) -> Outcome {
    let Some(dir) = instance_dir() else {
        return Outcome::Unavailable;
    };
    acquire_in(&dir, &lock_file_name(), paths)
}

/// Where the lock file lives: the per-user runtime dir on Linux
/// (tmpfs, mode 0700, cleared at logout — a stale file cannot outlive
/// the session), else beside `settings.json` (Windows `%APPDATA%`,
/// macOS Application Support, Linux config dir fallback).
fn instance_dir() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        // `var_os`: a non-UTF-8 runtime dir is legal and must not
        // silently change where the claim lives between launches
        // with different environments.
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
            let runtime = PathBuf::from(runtime);
            if runtime.is_absolute() && runtime_dir_is_private(&runtime) {
                return Some(runtime.join("samava"));
            }
        }
    }
    crate::storage::settings_path().and_then(|path| path.parent().map(|p| p.to_path_buf()))
}

/// The XDG spec requires the runtime dir to be private (mode 0700,
/// owned by the user). Only trust it for the token-bearing lock
/// file when it actually is: a misconfigured shared value (e.g.
/// `XDG_RUNTIME_DIR=/tmp`) would let another local account
/// pre-create `samava/instance.lock` pointing at its own server,
/// and a launch would forward its paths there, get an `OK`, and
/// exit without playing. Falling back to the config dir (inside
/// the user's home) keeps single-instance working safely.
#[cfg(unix)]
fn runtime_dir_is_private(path: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // Not a symlink (a link could point at a directory another
    // account controls), a real directory, no group/other access,
    // and owned by us: mode 0700 alone is not enough, since a
    // directory owned by another account with mode 0700 passes the
    // mode check while its owner can pre-plant `samava/` inside it
    // (or read/replace the token file through their ownership).
    if path
        .symlink_metadata()
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(true)
    {
        return false;
    }
    let Some(uid) = current_uid() else {
        return false;
    };
    std::fs::metadata(path)
        .map(|meta| meta.is_dir() && meta.uid() == uid && meta.permissions().mode() & 0o077 == 0)
        .unwrap_or(false)
}

/// Effective uid without a libc dependency: `/proc/self/status`
/// on Linux, else the owner of `$HOME` (the runtime dir is only
/// ever trusted on Linux in practice; elsewhere this is a
/// conservative cross-check and any doubt falls back to the
/// config directory).
#[cfg(unix)]
fn current_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("Uid:") {
                    // real, effective, saved, fs — effective is 2nd.
                    return rest.split_whitespace().nth(1)?.parse().ok();
                }
            }
        }
    }
    let home = std::env::var_os("HOME")?;
    std::fs::metadata(home).ok().map(|meta| meta.uid())
}

/// One instance per graphical session, not just per user: a launch
/// from SSH or a second desktop/RDP session must not forward into a
/// window on a display the user is not looking at (it would exit
/// silently and appear to do nothing). Different spellings of the
/// same display simply yield separate instances — benign.
fn lock_file_name() -> String {
    let session = session_key();
    if session.is_empty() {
        "instance.lock".to_string()
    } else {
        format!("instance-{:016x}.lock", hash64(session.as_bytes()))
    }
}

fn session_key() -> String {
    #[cfg(windows)]
    {
        std::env::var("SESSIONNAME").unwrap_or_default()
    }
    #[cfg(unix)]
    {
        let display = std::env::var("DISPLAY").unwrap_or_default();
        let wayland = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
        if display.is_empty() && wayland.is_empty() {
            String::new()
        } else {
            format!("{display}\0{wayland}")
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        String::new()
    }
}

fn hash64(bytes: &[u8]) -> u64 {
    // FNV-1a with a splitmix64 finaliser; only used to name a file.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash ^= hash >> 27;
    hash.wrapping_mul(0x94d0_49bb_1331_11eb)
}

fn acquire_in(dir: &Path, file_name: &str, paths: &[PathBuf]) -> Outcome {
    // Requests we cannot encode must not be forwarded half-way; run
    // as our own instance with the paths instead of dropping them.
    if encode_request("0".repeat(32).as_str(), paths).is_none() {
        return Outcome::Unavailable;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return Outcome::Unavailable;
    }
    // The claim directory holds the token file: on Unix it must be
    // a real (non-symlink), owner-only directory before anything
    // is written into it. A pre-planted symlink or a group/other-
    // writable directory would let another local account read the
    // token or pre-create the lock pointing at its own server.
    // Tighten best-effort, then verify; any doubt fails open (run
    // as a normal instance) rather than trusting the directory.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if dir
            .symlink_metadata()
            .map(|meta| meta.file_type().is_symlink() || !meta.is_dir())
            .unwrap_or(true)
        {
            return Outcome::Unavailable;
        }
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        if !runtime_dir_is_private(dir) {
            return Outcome::Unavailable;
        }
    }
    let lock_path = dir.join(file_name);
    // Bounded claim/forward loop: each pass either claims, forwards,
    // or clears one stale claim. The sleeps cover a primary that has
    // created the file but not finished writing it, and a primary
    // whose forward queue is momentarily full.
    for attempt in 0..6 {
        match try_claim(&lock_path) {
            Claim::Primary(instance) => return Outcome::Primary(instance),
            Claim::Unavailable => return Outcome::Unavailable,
            Claim::Exists => {}
        }
        match try_forward(&lock_path, paths) {
            Forward::Forwarded => return Outcome::Forwarded,
            Forward::UnsupportedVersion | Forward::ProtocolRejected => {
                return Outcome::Unavailable;
            }
            Forward::Busy => {
                if attempt == 5 {
                    return Outcome::Unavailable;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Forward::Stale(contents) => {
                // Give a just-started primary a moment to finish
                // writing / start accepting before declaring its
                // claim stale (it binds before creating the file, so
                // this is only the partial-write window).
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(80));
                    continue;
                }
                remove_if_unchanged(&lock_path, contents.as_deref());
            }
        }
    }
    Outcome::Unavailable
}

enum Claim {
    Primary(Instance),
    Exists,
    Unavailable,
}

fn try_claim(lock_path: &Path) -> Claim {
    // Bind first: the lock file must never point at a port nobody is
    // listening on yet (the accept backlog queues early secondaries
    // until the server thread starts).
    let listener = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(_) => return Claim::Unavailable,
    };
    let Ok(address) = listener.local_addr() else {
        return Claim::Unavailable;
    };
    let token = random_token();
    let contents = format!(
        "{LOCK_MAGIC}\nport={}\ntoken={token}\npid={}\n",
        address.port(),
        std::process::id()
    );
    // Publish the claim atomically (see publish_lock_file): a
    // secondary must never observe a created-but-unwritten lock
    // file, however slow this process is scheduled.
    match publish_lock_file(lock_path, &contents) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Claim::Exists;
        }
        Err(_) => return Claim::Unavailable,
    }

    let (tx, rx) = sync_channel::<ForwardedOpen>(FORWARD_QUEUE);
    let wake: WakeSlot = Arc::new(Mutex::new(None));
    let server_wake = wake.clone();
    let server_token = token.clone();
    let spawned = std::thread::Builder::new()
        .name("samava-instance".to_string())
        .spawn(move || serve(listener, server_token, tx, server_wake));
    if spawned.is_err() {
        let _ = std::fs::remove_file(lock_path);
        return Claim::Unavailable;
    }
    Claim::Primary(Instance {
        forwarded: rx,
        wake,
        lock_path: lock_path.to_path_buf(),
        token,
    })
}

/// Publish the lock file with its full contents visible from the
/// first instant: write a uniquely named temp file in the same
/// directory, then hard-link it to the lock name. `hard_link`
/// fails with AlreadyExists if the lock is taken (the claim
/// test-and-set) and the linked file is already complete, so the
/// old create-then-write window — a secondary reading an empty /
/// partial lock, declaring it stale after the grace sleeps, and
/// removing a live primary's claim — no longer exists. Where
/// hard links are unavailable (non-NTFS volume, exotic
/// filesystem) it falls back to the previous create_new + write,
/// whose partial-write window the acquire loop's grace sleeps
/// still cover.
fn publish_lock_file(lock_path: &Path, contents: &str) -> std::io::Result<()> {
    use std::sync::atomic::AtomicU64;
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let write_new = |path: &Path| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        file.write_all(contents.as_bytes())
    };
    for _ in 0..128 {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = lock_path.as_os_str().to_os_string();
        tmp_name.push(format!(".tmp-{}-{unique}", std::process::id()));
        let tmp = PathBuf::from(tmp_name);
        match write_new(&tmp) {
            Ok(()) => {
                let linked = std::fs::hard_link(&tmp, lock_path);
                let _ = std::fs::remove_file(&tmp);
                match linked {
                    Ok(()) => return Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        return Err(error);
                    }
                    // No hard links here: direct publish, exactly
                    // the pre-existing behaviour.
                    Err(_) => return write_new(lock_path),
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                continue; // stale temp name; try the next counter
            }
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free lock temp name",
    ))
}

enum Forward {
    Forwarded,
    /// Primary is alive but its queue is full; retry, then fail open.
    /// Never steal a live primary's claim over this.
    Busy,
    /// Previous primary is gone; carries the exact file contents read
    /// so removal can verify nothing changed underneath us.
    Stale(Option<Vec<u8>>),
    /// Lock file from a newer Samava; do not steal, run separately.
    UnsupportedVersion,
    /// The primary rejected our request itself (should not happen —
    /// `acquire_in` pre-validates); run separately, never steal.
    ProtocolRejected,
}

fn try_forward(lock_path: &Path, paths: &[PathBuf]) -> Forward {
    let contents = match read_bounded(lock_path, MAX_LOCK_BYTES) {
        Some(contents) => contents,
        // Vanished between claim and read (primary exited), unreadable,
        // or absurdly large: treat as stale; removal re-verifies.
        None => return Forward::Stale(None),
    };
    let info = match parse_lock_file(&contents) {
        Ok(info) => info,
        Err(ParseError::UnsupportedVersion) => return Forward::UnsupportedVersion,
        Err(ParseError::Corrupt) => return Forward::Stale(Some(contents)),
    };
    let Some(request) = encode_request(&info.token, paths) else {
        return Forward::ProtocolRejected;
    };
    let address = SocketAddr::from(([127, 0, 0, 1], info.port));
    let mut stream = match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
        Ok(stream) => stream,
        Err(_) => return Forward::Stale(Some(contents)),
    };
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    if stream.write_all(&request).is_err() {
        return Forward::Stale(Some(contents));
    }
    // Half-close so a primary that somehow waits for EOF still answers.
    let _ = stream.shutdown(std::net::Shutdown::Write);
    match read_ack(&mut stream).trim_end() {
        "OK" => Forward::Forwarded,
        "ERR busy" => Forward::Busy,
        "ERR protocol" => Forward::ProtocolRejected,
        // Token mismatch / garbage / EOF: the answering process is not
        // the owner of this lock file, so the claim is stale.
        _ => Forward::Stale(Some(contents)),
    }
}

/// Read the primary's one-line ack. A single `read` is not
/// enough: TCP may deliver "OK\n" in pieces, and treating a
/// partial "O" as garbage declared a live primary stale and
/// removed its claim. Bounded, stops at the newline / EOF.
fn read_ack(reader: &mut impl Read) -> String {
    let mut ack = Vec::new();
    let mut byte = [0u8; 1];
    while ack.len() < 32 {
        match reader.read(&mut byte) {
            Ok(1) => {
                ack.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            _ => break,
        }
    }
    String::from_utf8_lossy(&ack).into_owned()
}

fn read_bounded(path: &Path, max: u64) -> Option<Vec<u8>> {
    // The cap is enforced by the read itself (storage::read_bounded
    // takes at most max+1 bytes from a regular file), not by a
    // metadata pre-check + fs::read: a lock file that grows or is
    // swapped for a FIFO/device between stat and read could
    // otherwise allocate without bound or block forever.
    crate::storage::read_bounded(path, max)
        .ok()
        .filter(|bytes| bytes.len() as u64 <= max)
}

fn remove_if_unchanged(lock_path: &Path, expected: Option<&[u8]>) {
    // Only ever remove exactly what we read. If the file changed, a
    // successor claimed it and the next loop pass forwards to them.
    let Some(expected) = expected else {
        return;
    };
    if read_bounded(lock_path, MAX_LOCK_BYTES)
        .map(|now| now == expected)
        .unwrap_or(false)
    {
        let _ = std::fs::remove_file(lock_path);
    }
}

struct LockInfo {
    port: u16,
    token: String,
}

enum ParseError {
    Corrupt,
    UnsupportedVersion,
}

fn parse_lock_file(contents: &[u8]) -> Result<LockInfo, ParseError> {
    let text = std::str::from_utf8(contents).map_err(|_| ParseError::Corrupt)?;
    let mut lines = text.lines();
    match lines.next() {
        Some(line) if line == LOCK_MAGIC => {}
        Some(line) if line.starts_with("samava-instance-v") => {
            return Err(ParseError::UnsupportedVersion);
        }
        _ => return Err(ParseError::Corrupt),
    }
    let mut port = None;
    let mut token = None;
    for line in lines {
        if let Some(value) = line.strip_prefix("port=") {
            port = value.parse::<u16>().ok().filter(|port| *port != 0);
        } else if let Some(value) = line.strip_prefix("token=") {
            if value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
                token = Some(value.to_string());
            }
        }
    }
    match (port, token) {
        (Some(port), Some(token)) => Ok(LockInfo { port, token }),
        _ => Err(ParseError::Corrupt),
    }
}

// --- Wire protocol -------------------------------------------------
// `SAMAVA-OPEN 1 <token> <count>\n`, then per path `<len>\n<bytes>\n`
// where bytes are the raw path encoding (see `path_to_bytes`).

fn encode_request(token: &str, paths: &[PathBuf]) -> Option<Vec<u8>> {
    if paths.len() > MAX_FORWARDED_PATHS {
        return None;
    }
    let mut request = format!("SAMAVA-OPEN 1 {token} {}\n", paths.len()).into_bytes();
    for path in paths {
        if path.as_os_str().is_empty() {
            return None;
        }
        let bytes = path_to_bytes(path);
        if bytes.is_empty() || bytes.len() > MAX_PATH_BYTES {
            return None;
        }
        request.extend_from_slice(format!("{}\n", bytes.len()).as_bytes());
        request.extend_from_slice(&bytes);
        request.push(b'\n');
        if request.len() > MAX_REQUEST_BYTES {
            return None;
        }
    }
    Some(request)
}

#[cfg(unix)]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(windows)]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .flat_map(|unit| unit.to_le_bytes())
        .collect()
}

#[cfg(not(any(unix, windows)))]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    if bytes.contains(&0) {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec())))
}

#[cfg(windows)]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    if units.contains(&0) {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(&units)))
}

#[cfg(not(any(unix, windows)))]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    if bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes.to_vec()).ok().map(PathBuf::from)
}

fn serve(listener: TcpListener, token: String, tx: SyncSender<ForwardedOpen>, wake: WakeSlot) {
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // Transient accept error (e.g. fd exhaustion): brief pause
            // instead of a hot loop, then keep serving.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONCURRENT_CONNECTIONS {
            active.fetch_sub(1, Ordering::SeqCst);
            continue; // drop: a flood of local connections gets nothing
        }
        let conn_active = active.clone();
        let token = token.clone();
        let tx = tx.clone();
        let wake = wake.clone();
        let spawned = std::thread::Builder::new()
            .name("samava-instance-conn".to_string())
            .spawn(move || {
                // Guard, not a trailing fetch_sub: a panic in the
                // handler (e.g. in the wake callback) must not leak
                // the slot — eight leaks would refuse every later
                // forwarded open for the rest of the session.
                let _guard = ActiveGuard(conn_active);
                handle_connection(stream, &token, &tx, &wake);
            });
        if spawned.is_err() {
            active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Decrements the live-connection count on drop, panic or not.
struct ActiveGuard(Arc<AtomicUsize>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn handle_connection(
    stream: TcpStream,
    token: &str,
    tx: &SyncSender<ForwardedOpen>,
    wake: &WakeSlot,
) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut writer = stream;
    let mut reader = BufReader::new(read_half);
    let reply = match read_request(&mut reader, token) {
        Ok(paths) => match tx.try_send(ForwardedOpen { paths }) {
            Ok(()) => {
                // Wake the UI only after queueing, so the frame it
                // draws is guaranteed to see this open.
                // Poison-tolerant (see main.rs): one panicked
                // wake must not disable all later wakeups. Clone
                // the callback out so a panic in it cannot poison
                // the lock while held.
                let callback = wake.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if let Some(callback) = callback {
                    // A panicking wake must not kill this handler
                    // before the ack is written: the secondary
                    // would wait out its timeout, declare this
                    // live primary stale and steal its claim.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback()));
                }
                "OK\n"
            }
            Err(TrySendError::Full(_)) => "ERR busy\n",
            Err(TrySendError::Disconnected(_)) => "ERR\n",
        },
        Err(RequestError::BadToken) => "ERR\n",
        Err(RequestError::Protocol) => "ERR protocol\n",
    };
    let _ = writer.write_all(reply.as_bytes());
}

enum RequestError {
    BadToken,
    Protocol,
}

fn read_request(reader: &mut impl BufRead, token: &str) -> Result<Vec<PathBuf>, RequestError> {
    let header = read_line_bounded(reader, MAX_HEADER_BYTES).ok_or(RequestError::Protocol)?;
    let mut parts = header.split_whitespace();
    let (Some("SAMAVA-OPEN"), Some("1"), Some(given), Some(count), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return Err(RequestError::Protocol);
    };
    if !token_eq(given, token) {
        return Err(RequestError::BadToken);
    }
    let count: usize = count.parse().map_err(|_| RequestError::Protocol)?;
    if count > MAX_FORWARDED_PATHS {
        return Err(RequestError::Protocol);
    }
    let mut paths = Vec::with_capacity(count.min(1024));
    let mut total = 0usize;
    for _ in 0..count {
        let len_line = read_line_bounded(reader, 32).ok_or(RequestError::Protocol)?;
        let len: usize = len_line
            .trim_end()
            .parse()
            .map_err(|_| RequestError::Protocol)?;
        if len == 0 || len > MAX_PATH_BYTES {
            return Err(RequestError::Protocol);
        }
        total += len;
        if total > MAX_REQUEST_BYTES {
            return Err(RequestError::Protocol);
        }
        let mut bytes = vec![0u8; len];
        reader
            .read_exact(&mut bytes)
            .map_err(|_| RequestError::Protocol)?;
        let mut newline = [0u8; 1];
        reader
            .read_exact(&mut newline)
            .map_err(|_| RequestError::Protocol)?;
        if newline[0] != b'\n' {
            return Err(RequestError::Protocol);
        }
        paths.push(path_from_bytes(&bytes).ok_or(RequestError::Protocol)?);
    }
    Ok(paths)
}

/// One `\n`-terminated line, refusing anything longer than `max` so a
/// hostile/buggy peer cannot make us buffer without bound.
fn read_line_bounded(reader: &mut impl BufRead, max: usize) -> Option<String> {
    let mut line = String::new();
    let read = reader
        .by_ref()
        .take((max + 1) as u64)
        .read_line(&mut line)
        .ok()?;
    if read == 0 || read > max || !line.ends_with('\n') {
        return None;
    }
    Some(line)
}

fn token_eq(given: &str, expected: &str) -> bool {
    // Constant-time over the token length; lengths are public (32 hex).
    if given.len() != expected.len() {
        return false;
    }
    given
        .bytes()
        .zip(expected.bytes())
        .fold(0u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

// --- Token entropy ---------------------------------------------------

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    fill_random(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn fill_random(bytes: &mut [u8]) {
    #[cfg(unix)]
    {
        if let Ok(mut urandom) = std::fs::File::open("/dev/urandom") {
            if urandom.read_exact(bytes).is_ok() {
                return;
            }
        }
    }
    #[cfg(windows)]
    {
        if fill_random_windows(bytes) {
            return;
        }
    }
    // Fallback (no OS RNG reachable): splitmix64 over time, pid and
    // an ASLR address. Weaker, but the token file's per-user
    // permissions remain the primary gate.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut state =
        nanos ^ (u64::from(std::process::id()) << 32) ^ (bytes.as_ptr() as u64).rotate_left(17);
    for chunk in bytes.chunks_mut(8) {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        chunk.copy_from_slice(&z.to_le_bytes()[..chunk.len()]);
    }
}

/// BCryptGenRandom with the system-preferred RNG, dynamically loaded
/// exactly like media_session.rs loads combase: `bcrypt.dll` exists
/// since Windows Vista, so the Windows 7 legacy build is safe, and a
/// load failure just falls back to the hash entropy above.
#[cfg(windows)]
fn fill_random_windows(bytes: &mut [u8]) -> bool {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    }
    type BCryptGenRandomFn = unsafe extern "system" fn(*mut c_void, *mut u8, u32, u32) -> i32;
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    let name: Vec<u16> = "bcrypt.dll\0".encode_utf16().collect();
    // SAFETY: plain Win32 loader calls with NUL-terminated names; the
    // resolved function is called once with a valid buffer/length.
    // The module handle is intentionally leaked (one tiny load for
    // the process lifetime, as in media_session.rs).
    unsafe {
        let module = LoadLibraryW(name.as_ptr());
        if module.is_null() {
            return false;
        }
        let proc = GetProcAddress(module, b"BCryptGenRandom\0".as_ptr());
        if proc.is_null() {
            return false;
        }
        let gen_random: BCryptGenRandomFn = std::mem::transmute(proc);
        gen_random(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        ) >= 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "samava-instance-test-{}-{tag}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn primary(outcome: Outcome) -> Instance {
        match outcome {
            Outcome::Primary(instance) => instance,
            Outcome::Forwarded => panic!("expected Primary, got Forwarded"),
            Outcome::Unavailable => panic!("expected Primary, got Unavailable"),
        }
    }

    #[test]
    fn read_ack_reassembles_a_split_reply() {
        // One byte per read, as a fragmented TCP delivery would.
        struct Drip<'a>(&'a [u8]);
        impl Read for Drip<'_> {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                if self.0.is_empty() || out.is_empty() {
                    return Ok(0);
                }
                out[0] = self.0[0];
                self.0 = &self.0[1..];
                Ok(1)
            }
        }
        assert_eq!(read_ack(&mut Drip(b"OK\n")), "OK\n");
        assert_eq!(read_ack(&mut Drip(b"ERR busy\n")), "ERR busy\n");
        assert_eq!(read_ack(&mut Drip(b"")), "");
        // Unterminated garbage is bounded, never buffered forever.
        assert_eq!(read_ack(&mut Drip(&[b'x'; 100])).len(), 32);
    }

    #[test]
    fn publish_lock_file_is_complete_and_exclusive() {
        // The claim must appear with full contents in one step
        // (hard-link publish) and a second publish must lose
        // without touching the winner's file or leaving temps.
        let dir = temp_dir("publish");
        let lock = dir.join("instance.lock");
        publish_lock_file(&lock, "samava-instance-v1\nport=1\n").expect("first publish");
        assert_eq!(
            std::fs::read_to_string(&lock).expect("read lock"),
            "samava-instance-v1\nport=1\n"
        );
        let second = publish_lock_file(&lock, "samava-instance-v1\nport=2\n");
        assert_eq!(
            second.map_err(|e| e.kind()),
            Err(std::io::ErrorKind::AlreadyExists)
        );
        assert_eq!(
            std::fs::read_to_string(&lock).expect("read lock again"),
            "samava-instance-v1\nport=1\n"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .expect("list dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .filter(|name| name != "instance.lock")
            .collect();
        assert!(leftovers.is_empty(), "temp leftovers: {leftovers:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&lock)
                .expect("lock metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn active_guard_releases_its_slot_on_panic() {
        // A panicking connection handler must not leak its
        // concurrency slot (eight leaks = no forwarded opens
        // accepted for the rest of the session).
        let active = Arc::new(AtomicUsize::new(1));
        let guard_active = active.clone();
        let result = std::panic::catch_unwind(move || {
            let _guard = ActiveGuard(guard_active);
            panic!("handler blew up");
        });
        assert!(result.is_err());
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn read_bounded_rejects_oversized_and_non_regular_lock_files() {
        // A lock path replaced by a huge file or a FIFO must fail
        // fast (stale-claim path), never OOM or hang a launch/exit.
        let dir = temp_dir("bounded");
        let big = dir.join("instance.lock");
        std::fs::write(&big, vec![b'x'; (MAX_LOCK_BYTES as usize) + 1]).expect("write big");
        assert!(read_bounded(&big, MAX_LOCK_BYTES).is_none());
        assert!(read_bounded(&dir, MAX_LOCK_BYTES).is_none());
        #[cfg(unix)]
        {
            let fifo = dir.join("fifo.lock");
            let made = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if made {
                assert!(read_bounded(&fifo, MAX_LOCK_BYTES).is_none());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_file_round_trip_and_version_gate() {
        let token = "0123456789abcdef0123456789abcdef";
        let contents = format!("{LOCK_MAGIC}\nport=4242\ntoken={token}\npid=7\n");
        let info = parse_lock_file(contents.as_bytes()).ok().expect("parse");
        assert_eq!(info.port, 4242);
        assert_eq!(info.token, token);
        // A newer Samava's claim is recognised, never treated corrupt.
        let newer = format!("samava-instance-v2\nport=4242\ntoken={token}\n");
        assert!(matches!(
            parse_lock_file(newer.as_bytes()),
            Err(ParseError::UnsupportedVersion)
        ));
        for corrupt in [
            "",
            "garbage\n",
            "samava-instance-v1\nport=0\ntoken=0123456789abcdef0123456789abcdef\n",
            "samava-instance-v1\nport=4242\ntoken=short\n",
            "samava-instance-v1\nport=99999\ntoken=0123456789abcdef0123456789abcdef\n",
        ] {
            assert!(
                matches!(
                    parse_lock_file(corrupt.as_bytes()),
                    Err(ParseError::Corrupt)
                ),
                "{corrupt:?}"
            );
        }
    }

    #[test]
    fn protocol_round_trip_unicode_duplicates_and_empty() {
        let token = "a".repeat(32);
        let paths = vec![
            PathBuf::from("/music/آهنگ one.mp3"),
            PathBuf::from("/music/آهنگ one.mp3"), // duplicates preserved
            PathBuf::from("/music/with\nnewline.flac"),
            PathBuf::from("/music folder"),
        ];
        let request = encode_request(&token, &paths).expect("encode");
        let mut reader = BufReader::new(&request[..]);
        assert_eq!(read_request(&mut reader, &token).ok(), Some(paths));
        // Empty list = raise-window request.
        let request = encode_request(&token, &[]).expect("encode empty");
        let mut reader = BufReader::new(&request[..]);
        assert_eq!(read_request(&mut reader, &token).ok(), Some(Vec::new()));
        // Wrong token, garbage header, oversized count, truncated body.
        let request = encode_request(&token, &[PathBuf::from("/x.mp3")]).expect("encode");
        let mut reader = BufReader::new(&request[..]);
        assert!(matches!(
            read_request(&mut reader, &"b".repeat(32)),
            Err(RequestError::BadToken)
        ));
        for bad in [
            &b"HELLO\n"[..],
            b"SAMAVA-OPEN 1 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 99999\n",
            b"SAMAVA-OPEN 1 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 1\n10\nshort",
            b"SAMAVA-OPEN 1 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 1\n0\n\n",
        ] {
            let mut reader = BufReader::new(bad);
            assert!(read_request(&mut reader, &token).is_err(), "{bad:?}");
        }
        // Unencodable requests fail open instead of forwarding.
        assert!(encode_request(&token, &[PathBuf::new()]).is_none());
        assert!(encode_request(
            &token,
            &vec![PathBuf::from("/x.mp3"); MAX_FORWARDED_PATHS + 1]
        )
        .is_none());
    }

    #[cfg(unix)]
    #[test]
    fn protocol_preserves_non_utf8_paths() {
        use std::os::unix::ffi::OsStringExt;
        let token = "c".repeat(32);
        let path = PathBuf::from(std::ffi::OsString::from_vec(
            b"/music/bad-\xff-name.mp3".to_vec(),
        ));
        let request = encode_request(&token, std::slice::from_ref(&path)).expect("encode");
        let mut reader = BufReader::new(&request[..]);
        assert_eq!(read_request(&mut reader, &token).ok(), Some(vec![path]));
    }

    #[test]
    fn second_launch_forwards_and_guard_cleans_up() {
        let dir = temp_dir("forward");
        let instance = primary(acquire_in(&dir, "instance.lock", &[]));
        let lock = dir.join("instance.lock");
        assert!(lock.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&lock).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "token file must be owner-only");
        }
        let paths = vec![PathBuf::from("/music/آهنگ.mp3"), PathBuf::from("/folder")];
        assert!(matches!(
            acquire_in(&dir, "instance.lock", &paths),
            Outcome::Forwarded
        ));
        let forwarded = instance
            .forwarded
            .recv_timeout(Duration::from_secs(2))
            .expect("forwarded paths");
        assert_eq!(forwarded.paths, paths);
        // Empty second launch forwards as raise-window.
        assert!(matches!(
            acquire_in(&dir, "instance.lock", &[]),
            Outcome::Forwarded
        ));
        assert!(instance
            .forwarded
            .recv_timeout(Duration::from_secs(2))
            .expect("raise")
            .paths
            .is_empty());
        drop(instance);
        assert!(!lock.exists(), "guard removes its lock file");
        // And the next launch claims cleanly.
        let _again = primary(acquire_in(&dir, "instance.lock", &[]));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stale_and_corrupt_claims_are_recovered() {
        let dir = temp_dir("stale");
        let lock = dir.join("instance.lock");
        // Dead primary: file points at a port nobody listens on.
        let dead_port = TcpListener::bind(("127.0.0.1", 0))
            .expect("bind")
            .local_addr()
            .expect("addr")
            .port();
        std::fs::write(
            &lock,
            format!(
                "{LOCK_MAGIC}\nport={dead_port}\ntoken={}\npid=999999\n",
                "d".repeat(32)
            ),
        )
        .expect("write stale");
        let _instance = primary(acquire_in(
            &dir,
            "instance.lock",
            &[PathBuf::from("/x.mp3")],
        ));
        drop(_instance);
        // Corrupt file (crash mid-write).
        std::fs::write(&lock, "samava-instance-v1\nport=").expect("write corrupt");
        let _instance = primary(acquire_in(&dir, "instance.lock", &[]));
        drop(_instance);
        // Newer version: never stolen, fail open, file untouched.
        let newer = format!(
            "samava-instance-v99\nport={dead_port}\ntoken={}\n",
            "e".repeat(32)
        );
        std::fs::write(&lock, &newer).expect("write newer");
        assert!(matches!(
            acquire_in(&dir, "instance.lock", &[]),
            Outcome::Unavailable
        ));
        assert_eq!(std::fs::read_to_string(&lock).expect("read"), newer);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn full_queue_fails_open_without_stealing_claim() {
        let dir = temp_dir("busy");
        let instance = primary(acquire_in(&dir, "instance.lock", &[]));
        let lock = dir.join("instance.lock");
        let claim = std::fs::read(&lock).expect("claim contents");
        // Fill the forward queue without draining it.
        for _ in 0..FORWARD_QUEUE {
            assert!(matches!(
                acquire_in(&dir, "instance.lock", &[PathBuf::from("/x.mp3")]),
                Outcome::Forwarded
            ));
        }
        // Next launch cannot queue: it must fail open (run its own
        // window) and must not delete the live primary's claim.
        assert!(matches!(
            acquire_in(&dir, "instance.lock", &[PathBuf::from("/y.mp3")]),
            Outcome::Unavailable
        ));
        assert_eq!(std::fs::read(&lock).expect("claim still there"), claim);
        drop(instance);
        std::fs::remove_dir_all(&dir).ok();
    }
    #[cfg(unix)]
    #[test]
    fn runtime_dir_must_be_private_to_hold_the_lock() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("runtime-privacy");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod 700");
        assert!(runtime_dir_is_private(&dir));
        // Group/other access (a shared or misconfigured runtime
        // dir) is not trusted with the token file.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod 755");
        assert!(!runtime_dir_is_private(&dir));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750)).expect("chmod 750");
        assert!(!runtime_dir_is_private(&dir));
        // A symlink to a private directory is not trusted either:
        // where it points can change under us.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod 700");
        let link = dir.with_extension("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&dir, &link).expect("symlink runtime");
        assert!(!runtime_dir_is_private(&link));
        let _ = std::fs::remove_file(&link);
        // A file or a missing path is not a runtime dir.
        let file = dir.join("plain");
        std::fs::write(&file, b"x").expect("write file");
        assert!(!runtime_dir_is_private(&file));
        assert!(!runtime_dir_is_private(&dir.join("missing")));
        std::fs::remove_dir_all(&dir).ok();
    }
}

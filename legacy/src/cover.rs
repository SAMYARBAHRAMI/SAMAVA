// Legacy (Windows 7/8) copy of main cover.rs, adapted to image 0.24
// (`image::io::Reader`/`Limits`). Keep in sync otherwise.
//! Embedded cover art: extraction, bounded decode and a small LRU cache.
//!
//! Lightweight by design, matching the rest of Samava:
//! - Art is probed **on demand for the playing track only** (plus the
//!   next queue entry, prefetched), never for the whole library, so a
//!   10k-track folder costs nothing until a song actually plays.
//! - Every stage is bounded: encoded bytes, decoded dimensions and
//!   pixels, the downscaled thumbnail, and the cache itself (entries
//!   *and* the negative "no art" results). A hostile or corrupt tag
//!   cannot put unbounded memory into the process.
//! - Only JPEG and PNG are decoded — the two formats embedded art
//!   actually uses (ID3 APIC, FLAC PICTURE, MP4 covr, Vorbis
//!   METADATA_BLOCK_PICTURE). Anything else falls back to the disc.
//! - Fully offline: bytes come from the local file (or a `cover.jpg`
//!   style image sitting next to it), never from the network.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::path::{Path, PathBuf};

/// Largest encoded picture we will even try to decode (8 MiB covers
/// virtually all real-world embedded art; bigger is skipped, not
/// truncated — a truncated JPEG is garbage anyway).
pub const MAX_ENCODED_BYTES: usize = 8 * 1024 * 1024;
/// Decoded dimension / pixel ceilings, checked from the image header
/// before any pixel buffer is allocated.
pub const MAX_DIMENSION: u32 = 4096;
pub const MAX_PIXELS: u64 = 8 * 1024 * 1024;
/// Thumbnail edge the UI texture is capped at. The now-playing art is
/// drawn ~144 pt, so 256 px stays crisp up to ~1.75x DPI scaling
/// while one cached texture is at most 256 KiB of RGBA.
pub const THUMB_EDGE: u32 = 256;
/// Cache entries kept (positive and negative together). 8 x 256 KiB
/// is a 2 MiB ceiling; skipping around a queue reuses recent art.
pub const CACHE_ENTRIES: usize = 8;

/// A decoded, downscaled cover ready to upload as a UI texture.
#[derive(Clone, Debug, PartialEq)]
pub struct CoverImage {
    pub width: u32,
    pub height: u32,
    /// RGBA, unmultiplied, row-major, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// Mean colour of the art (sampled), for the soft halo behind it.
    pub average_rgb: [u8; 3],
}

/// Bounded least-recently-used cache. `get`/`contains` distinction:
/// `get` touches (marks most-recent), `peek` does not. Eviction is
/// by entry count; callers keep values small (see module docs).
pub struct LruCache<K, V> {
    capacity: usize,
    map: HashMap<K, V>,
    order: VecDeque<K>, // front = least recently used
}

impl<K: Clone + Eq + Hash, V> LruCache<K, V> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    fn touch(&mut self, key: &K) {
        // Already most-recent (the playing track is touched every
        // frame): no scan, no key clone, no deque shuffle.
        if self.order.back() == Some(key) {
            return;
        }
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(key.clone());
        }
    }

    /// Look up and mark most-recently-used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        if self.map.contains_key(key) {
            self.touch(key);
        }
        self.map.get(key)
    }

    /// Look up without affecting eviction order (per-frame UI reads).
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.map.get(key)
    }

    // Only the tests read membership without touching order;
    // production code uses get/peek.
    #[cfg(test)]
    pub fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// Drop one entry (track removed from the library: a later
    /// re-import of the same path may be a different file with
    /// different art, and must not resurrect the cached picture —
    /// or the cached "no art" — of the old one).
    pub fn remove(&mut self, key: &K) {
        if self.map.remove(key).is_some() {
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub fn insert(&mut self, key: K, value: V) {
        if self.map.insert(key.clone(), value).is_some() {
            self.touch(&key);
            return;
        }
        self.order.push_back(key);
        while self.map.len() > self.capacity {
            match self.order.pop_front() {
                Some(evicted) => {
                    self.map.remove(&evicted);
                }
                None => break,
            }
        }
    }
}

/// JPEG/PNG magic sniff. The tag's declared media type is routinely
/// wrong (`image/jpg`, empty, `-->`), so trust the bytes, not the label.
fn sniff_format(bytes: &[u8]) -> Option<image::ImageFormat> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(image::ImageFormat::Jpeg)
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some(image::ImageFormat::Png)
    } else {
        None
    }
}

/// EXIF orientation (1..=8) from a JPEG APP1 `Exif` segment or a PNG
/// `eXIf` chunk, when present. Camera/phone folder art (and some
/// embedded pictures) store pixels sideways and rely on this tag;
/// the `image` decoders do not apply it, so without this the cover
/// showed rotated/flipped. Hand-parsed with checked bounds (the
/// legacy `image` 0.24 has no orientation API): every offset/length
/// is validated against the slice, and anything malformed is simply
/// "no orientation" (the picture still shows, unrotated).
fn exif_orientation(bytes: &[u8], format: image::ImageFormat) -> Option<u16> {
    fn tiff_orientation(tiff: &[u8]) -> Option<u16> {
        let little = match tiff.get(..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let u16_at = |offset: usize| -> Option<u16> {
            let raw = tiff.get(offset..offset.checked_add(2)?)?;
            Some(if little {
                u16::from_le_bytes([raw[0], raw[1]])
            } else {
                u16::from_be_bytes([raw[0], raw[1]])
            })
        };
        let u32_at = |offset: usize| -> Option<u32> {
            let raw = tiff.get(offset..offset.checked_add(4)?)?;
            Some(if little {
                u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])
            } else {
                u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]])
            })
        };
        if u16_at(2)? != 42 {
            return None;
        }
        let ifd = usize::try_from(u32_at(4)?).ok()?;
        // A real IFD0 has a handful of entries; cap the scan so a
        // crafted count cannot make us walk the whole picture.
        let entries = usize::from(u16_at(ifd)?).min(512);
        for i in 0..entries {
            let entry = ifd.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
            if u16_at(entry)? != 0x0112 {
                continue;
            }
            // Orientation is a SHORT (type 3); a few writers emit a
            // LONG (type 4). Both store the value inline.
            let value = match (
                u16_at(entry.checked_add(2)?)?,
                u32_at(entry.checked_add(4)?)?,
            ) {
                (3, count) if count >= 1 => u32::from(u16_at(entry.checked_add(8)?)?),
                (4, 1) => u32_at(entry.checked_add(8)?)?,
                _ => return None,
            };
            return u16::try_from(value).ok().filter(|v| (1..=8).contains(v));
        }
        None
    }

    match format {
        image::ImageFormat::Jpeg => {
            // Walk marker segments until SOS/EOI; APP1 segments that
            // start with `Exif\0\0` carry a TIFF block.
            let mut pos = 2usize; // past SOI (sniffed FF D8 FF)
            loop {
                if bytes.get(pos)? != &0xff {
                    return None;
                }
                // Skip padding 0xFF bytes before the marker code.
                while bytes.get(pos + 1) == Some(&0xff) {
                    pos += 1;
                }
                let marker = *bytes.get(pos + 1)?;
                match marker {
                    // Standalone markers carry no length (TEM, RSTn).
                    0x01 | 0xd0..=0xd7 => pos += 2,
                    // SOS (compressed data follows) / EOI: done.
                    0xda | 0xd9 => return None,
                    _ => {
                        let len = usize::from(u16::from_be_bytes([
                            *bytes.get(pos + 2)?,
                            *bytes.get(pos + 3)?,
                        ]));
                        if len < 2 {
                            return None;
                        }
                        let payload = bytes.get(pos + 4..pos.checked_add(2)?.checked_add(len)?)?;
                        if marker == 0xe1 {
                            if let Some(tiff) = payload.strip_prefix(b"Exif\0\0") {
                                return tiff_orientation(tiff);
                            }
                        }
                        pos += 2 + len;
                    }
                }
            }
        }
        image::ImageFormat::Png => {
            // Chunks: length, type, data, CRC. `eXIf` data is a raw
            // TIFF block; it precedes IDAT in a valid file.
            let mut pos = 8usize; // past the signature (sniffed)
            loop {
                let len = usize::try_from(u32::from_be_bytes([
                    *bytes.get(pos)?,
                    *bytes.get(pos + 1)?,
                    *bytes.get(pos + 2)?,
                    *bytes.get(pos + 3)?,
                ]))
                .ok()?;
                let kind = bytes.get(pos + 4..pos + 8)?;
                let data = bytes.get(pos + 8..pos.checked_add(8)?.checked_add(len)?)?;
                match kind {
                    b"eXIf" => return tiff_orientation(data),
                    b"IDAT" | b"IEND" => return None,
                    _ => pos = pos.checked_add(12)?.checked_add(len)?,
                }
            }
        }
        _ => None,
    }
}

/// Decode encoded JPEG/PNG bytes into a bounded thumbnail.
/// `None` for unsupported, oversized or corrupt data — never panics
/// on hostile input (the caller also catch_unwinds the worker).
pub fn decode_cover_bytes(bytes: &[u8]) -> Option<CoverImage> {
    if bytes.is_empty() || bytes.len() > MAX_ENCODED_BYTES {
        return None;
    }
    let format = sniff_format(bytes)?;
    let mut reader = image::io::Reader::with_format(std::io::Cursor::new(bytes), format);
    // Hard allocation ceiling inside the decoder itself, on top of
    // the header checks below (defense in depth for crafted files).
    let mut limits = image::io::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(48 * 1024 * 1024);
    reader.limits(limits);
    let (width, height) = reader.into_dimensions().ok()?;
    if width == 0
        || height == 0
        || width > MAX_DIMENSION
        || height > MAX_DIMENSION
        || width as u64 * height as u64 > MAX_PIXELS
    {
        return None;
    }
    // into_dimensions consumed the reader; rebuild for the decode.
    let mut reader = image::io::Reader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::io::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(48 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    // thumbnail() is the fast box-filter downscale, but it upscales
    // small images to fill the box — only call it when shrinking.
    let thumb = if width > THUMB_EDGE || height > THUMB_EDGE {
        decoded.thumbnail(THUMB_EDGE, THUMB_EDGE)
    } else {
        decoded
    };
    // Apply the EXIF orientation tag (camera/phone art is often
    // stored sideways); after the thumbnail, so the transform works
    // on at most 256x256 pixels. Mapping per the EXIF spec.
    let thumb = match exif_orientation(bytes, format) {
        Some(2) => thumb.fliph(),
        Some(3) => thumb.rotate180(),
        Some(4) => thumb.flipv(),
        Some(5) => thumb.rotate90().fliph(),
        Some(6) => thumb.rotate90(),
        Some(7) => thumb.rotate270().fliph(),
        Some(8) => thumb.rotate270(),
        _ => thumb,
    }
    .to_rgba8();
    let (width, height) = thumb.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let rgba = thumb.into_raw();
    let average_rgb = average_rgb(&rgba);
    Some(CoverImage {
        width,
        height,
        rgba,
        average_rgb,
    })
}

/// Mean colour over a strided sample (at most ~1024 pixels read),
/// ignoring (near-)transparent pixels so a PNG logo on transparency
/// does not wash the halo out to black.
fn average_rgb(rgba: &[u8]) -> [u8; 3] {
    let pixels = rgba.len() / 4;
    if pixels == 0 {
        return [0x9a, 0x7a, 0xf5]; // Samava accent
    }
    let step = (pixels / 1024).max(1);
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    let mut i = 0usize;
    while i < pixels {
        let px = &rgba[i * 4..i * 4 + 4];
        if px[3] >= 16 {
            r += px[0] as u64;
            g += px[1] as u64;
            b += px[2] as u64;
            n += 1;
        }
        i += step;
    }
    if n == 0 {
        return [0x9a, 0x7a, 0xf5];
    }
    [(r / n) as u8, (g / n) as u8, (b / n) as u8]
}

/// Rank an embedded picture for "the cover": front cover first, then
/// unlabelled/other art, icons last. Lower is better.
fn visual_rank(usage: Option<symphonia::core::meta::StandardVisualKey>) -> u8 {
    use symphonia::core::meta::StandardVisualKey as K;
    match usage {
        Some(K::FrontCover) => 0,
        None => 1,
        Some(K::Media) | Some(K::Illustration) | Some(K::LeadArtistPerformerSoloist) => 2,
        Some(K::BackCover) | Some(K::Leaflet) => 3,
        Some(K::FileIcon) | Some(K::OtherIcon) => 5,
        Some(_) => 4,
    }
}

/// Decode the best picture out of a metadata revision set. Prefers
/// the front cover; among equals, the largest picture (the sharp
/// one) that still fits the encoded-size bound. Candidates are
/// tried in that order until one actually decodes: a corrupt or
/// truncated front cover must not hide a perfectly good back
/// cover / booklet image sitting next to it in the same tag (the
/// folder-art path already fell through this way).
fn decode_best_visual<'a>(
    visuals: impl Iterator<Item = &'a symphonia::core::meta::Visual>,
) -> Option<CoverImage> {
    let mut candidates: Vec<&'a symphonia::core::meta::Visual> = visuals
        .filter(|v| !v.data.is_empty() && v.data.len() <= MAX_ENCODED_BYTES)
        .filter(|v| sniff_format(&v.data).is_some())
        .collect();
    candidates.sort_by_key(|v| (visual_rank(v.usage), std::cmp::Reverse(v.data.len())));
    // Bounded attempts: a tag stuffed with broken pictures must not
    // keep the cover worker decoding all of them.
    candidates
        .into_iter()
        .take(8)
        .find_map(|v| decode_cover_bytes(&v.data))
}

/// Folder-art file names tried (in order) when a track has no embedded
/// picture — the convention every desktop player honours. Exact names
/// only, no directory scan, so this stays O(1) stat calls.
const FOLDER_ART_NAMES: &[&str] = &[
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "front.jpg",
    "front.jpeg",
    "front.png",
    "album.jpg",
    "album.jpeg",
    "album.png",
    "Cover.jpg",
    "Cover.jpeg",
    "Cover.png",
    "Folder.jpg",
    "Folder.jpeg",
    "Folder.png",
    "Front.jpg",
    "Front.jpeg",
    "Front.png",
    // Windows Media Player / Explorer convention, and uppercase
    // extensions (case-sensitive filesystems on Linux).
    "AlbumArt.jpg",
    "albumart.jpg",
    "AlbumArt.png",
    // Windows Media Player's small variant, often the only art
    // left beside WMA/MP3 rips from that era.
    "AlbumArtSmall.jpg",
    "albumart_small.jpg",
    "cover.JPG",
    "cover.PNG",
    "folder.JPG",
    "folder.PNG",
    "front.JPG",
    "front.PNG",
];

fn folder_art(track_path: &Path) -> Option<CoverImage> {
    let dir = track_path.parent()?;
    for name in FOLDER_ART_NAMES {
        let candidate: PathBuf = dir.join(name);
        // Size gate before reading: a stray 500 MB "cover.jpg" must
        // not be pulled into memory.
        let Ok(meta) = std::fs::metadata(&candidate) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ENCODED_BYTES as u64 {
            continue;
        }
        // Bounded read, not fs::read: the metadata gate above is a
        // pre-check only — a file growing (or swapped) between stat
        // and read must not be pulled into memory whole before
        // decode_cover_bytes can reject it for size.
        if let Ok(bytes) = crate::storage::read_bounded(&candidate, MAX_ENCODED_BYTES as u64) {
            if bytes.len() <= MAX_ENCODED_BYTES {
                if let Some(image) = decode_cover_bytes(&bytes) {
                    return Some(image);
                }
            }
        }
    }
    None
}

/// Extract cover art for one track: embedded picture first (Symphonia
/// metadata — ID3 APIC, FLAC PICTURE, MP4 covr, Vorbis picture block,
/// …), then folder art next to the file. Runs on a worker thread;
/// `None` simply means "draw the fallback disc".
pub fn extract_cover(path: &Path) -> Option<CoverImage> {
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::{Limit, MetadataOptions};
    use symphonia::core::probe::Hint;

    // Regular files only, like the probe/decoder paths: opening a
    // FIFO/device (a library path replaced since import) would block
    // this worker — and every later cover request — forever.
    // open_regular_file checks the opened handle, so a path swapped
    // for a FIFO after a stat cannot block the open either.
    if let Ok(file) = crate::storage::open_regular_file(path) {
        let stream = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        // Ask the demuxer to bound what it materialises: we only
        // want the picture, so tag text is capped hard and visuals
        // at our own encoded-size ceiling. Caveat (audited
        // 2026-12-13): Symphonia 0.5.5's metadata parsers ignore
        // MetadataOptions, so an oversized APIC frame still lands
        // in RAM transiently on this worker before decode_best_visual
        // rejects it; the decode/cache bounds below are the ones
        // that actually hold today.
        let metadata_options = MetadataOptions {
            limit_metadata_bytes: Limit::Maximum(256 * 1024),
            limit_visual_bytes: Limit::Maximum(MAX_ENCODED_BYTES),
        };
        if let Ok(mut probed) = symphonia::default::get_probe().format(
            &hint,
            stream,
            &FormatOptions::default(),
            &metadata_options,
        ) {
            // Both metadata sources: some containers surface pictures
            // only via the format reader, others only via the probe.
            // Decode from the borrowed bytes while the probe is
            // alive: copying the picture out first duplicated up to
            // 8 MiB of encoded art on the worker for nothing.
            if let Some(revision) = probed.metadata.get() {
                if let Some(revision) = revision.current() {
                    if let Some(image) = decode_best_visual(revision.visuals().iter()) {
                        return Some(image);
                    }
                }
            }
            if let Some(revision) = probed.format.metadata().current() {
                if let Some(image) = decode_best_visual(revision.visuals().iter()) {
                    return Some(image);
                }
            }
        }
    }
    folder_art(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(width, height, image::Rgb(rgb));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .expect("encode png fixture");
        out.into_inner()
    }

    fn jpeg_bytes(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(width, height, image::Rgb(rgb));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, image::ImageFormat::Jpeg)
            .expect("encode jpeg fixture");
        out.into_inner()
    }

    #[test]
    fn decodes_png_and_jpeg_and_downscales() {
        let png = decode_cover_bytes(&png_bytes(800, 600, [200, 40, 60])).expect("png cover");
        assert_eq!((png.width, png.height), (256, 192));
        assert_eq!(png.rgba.len(), 256 * 192 * 4);
        assert!(png.average_rgb[0] > 180 && png.average_rgb[1] < 70);

        let jpg = decode_cover_bytes(&jpeg_bytes(1000, 1000, [30, 90, 220])).expect("jpeg cover");
        assert_eq!((jpg.width, jpg.height), (256, 256));
        assert!(jpg.average_rgb[2] > 180, "avg {:?}", jpg.average_rgb);

        // Small art is never upscaled.
        let small = decode_cover_bytes(&png_bytes(64, 64, [1, 2, 3])).expect("small cover");
        assert_eq!((small.width, small.height), (64, 64));
    }

    #[test]
    fn rejects_garbage_oversized_and_unsupported() {
        assert!(decode_cover_bytes(&[]).is_none());
        assert!(decode_cover_bytes(b"not an image at all").is_none());
        // GIF magic: real image, unsupported format -> fallback disc.
        assert!(decode_cover_bytes(b"GIF89a\x01\x00\x01\x00\x80\x00\x00").is_none());
        // Truncated PNG header.
        assert!(decode_cover_bytes(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]).is_none());
        // Over the encoded-size ceiling, even with valid magic.
        let mut huge = vec![0xff, 0xd8, 0xff];
        huge.resize(MAX_ENCODED_BYTES + 1, 0);
        assert!(decode_cover_bytes(&huge).is_none());
        // Header claims enormous dimensions (PNG IHDR 100000x100000):
        // rejected from the header, before allocating pixels.
        let mut bomb = png_bytes(4, 4, [0, 0, 0]);
        bomb[16..20].copy_from_slice(&100_000u32.to_be_bytes());
        bomb[20..24].copy_from_slice(&100_000u32.to_be_bytes());
        assert!(decode_cover_bytes(&bomb).is_none());
    }

    #[test]
    fn lru_cache_is_bounded_and_touches() {
        let mut cache: LruCache<&str, i32> = LruCache::new(3);
        cache.insert("a", 1);
        cache.insert("b", 2);
        cache.insert("c", 3);
        assert_eq!(cache.get(&"a"), Some(&1)); // a now most-recent
        cache.insert("d", 4); // evicts b (least recent), not a
        assert_eq!(cache.len(), 3);
        assert!(cache.contains(&"a") && cache.contains(&"c") && cache.contains(&"d"));
        assert!(!cache.contains(&"b"));
        // peek does not rescue from eviction.
        assert_eq!(cache.peek(&"c"), Some(&3));
        cache.insert("e", 5);
        assert!(!cache.contains(&"c"));
        // Re-insert updates in place without growing.
        cache.insert("e", 55);
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.peek(&"e"), Some(&55));
        assert!(!cache.is_empty());
    }

    #[test]
    fn corrupt_front_cover_falls_through_to_next_picture() {
        use symphonia::core::meta::{StandardVisualKey, Visual};
        let visual = |usage, data: Vec<u8>| Visual {
            media_type: "image/png".to_string(),
            dimensions: None,
            bits_per_pixel: None,
            color_mode: None,
            usage: Some(usage),
            tags: Vec::new(),
            data: data.into_boxed_slice(),
        };
        // Front cover has PNG magic but a corrupt body; the back
        // cover is intact and must be used instead of the disc.
        let mut corrupt = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        corrupt.resize(512, 0);
        let visuals = [
            visual(StandardVisualKey::FrontCover, corrupt),
            visual(
                StandardVisualKey::BackCover,
                png_bytes(80, 80, [10, 200, 120]),
            ),
        ];
        let art = decode_best_visual(visuals.iter()).expect("back cover fallback");
        assert_eq!((art.width, art.height), (80, 80));
        // All corrupt -> None (fallback disc), never a panic.
        let visuals = [visual(
            StandardVisualKey::FrontCover,
            vec![0xff, 0xd8, 0xff, 0],
        )];
        assert!(decode_best_visual(visuals.iter()).is_none());
    }

    #[test]
    fn lru_cache_remove_and_clear() {
        let mut cache: LruCache<&str, i32> = LruCache::new(3);
        cache.insert("a", 1);
        cache.insert("b", 2);
        cache.remove(&"a");
        assert!(!cache.contains(&"a") && cache.contains(&"b"));
        cache.remove(&"missing"); // no-op, no panic
        cache.insert("c", 3);
        cache.insert("d", 4);
        cache.insert("e", 5); // evicts b, the least recent
        assert!(!cache.contains(&"b") && cache.len() == 3);
        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn folder_art_fallback_and_missing() {
        let dir = std::env::temp_dir().join(format!("samava-cover-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let track = dir.join("song.flac");
        std::fs::write(&track, b"not really flac").expect("track");
        // No embedded art, no folder art -> None (fallback disc).
        assert!(extract_cover(&track).is_none());
        std::fs::write(dir.join("cover.png"), png_bytes(300, 300, [10, 200, 120])).expect("cover");
        let art = extract_cover(&track).expect("folder art");
        assert_eq!((art.width, art.height), (256, 256));
        assert!(art.average_rgb[1] > 170);
        // AlbumArt.jpg (Windows convention) is honoured too.
        std::fs::remove_file(dir.join("cover.png")).expect("remove cover");
        std::fs::write(dir.join("AlbumArt.jpg"), jpeg_bytes(90, 90, [200, 40, 60]))
            .expect("albumart");
        let art = extract_cover(&track).expect("AlbumArt folder art");
        assert_eq!((art.width, art.height), (90, 90));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn embedded_apic_art_is_extracted_from_mp3() {
        // Hand-built ID3v2.3 tag with an APIC frame (front cover,
        // PNG) in front of the existing tagged fixture's audio.
        let png = png_bytes(120, 90, [250, 180, 20]);
        let mut apic: Vec<u8> = vec![0x03]; // UTF-8 text encoding
        apic.extend_from_slice(b"image/png\0");
        apic.push(0x03); // picture type: front cover
        apic.push(0x00); // empty description, NUL-terminated
        apic.extend_from_slice(&png);
        let mut frame: Vec<u8> = Vec::new();
        frame.extend_from_slice(b"APIC");
        frame.extend_from_slice(&(apic.len() as u32).to_be_bytes());
        frame.extend_from_slice(&[0, 0]); // flags
        frame.extend_from_slice(&apic);
        let mut tag: Vec<u8> = Vec::new();
        tag.extend_from_slice(b"ID3\x03\x00\x00");
        let size = frame.len() as u32;
        tag.extend_from_slice(&[
            ((size >> 21) & 0x7f) as u8,
            ((size >> 14) & 0x7f) as u8,
            ((size >> 7) & 0x7f) as u8,
            (size & 0x7f) as u8,
        ]);
        tag.extend_from_slice(&frame);

        let dir = std::env::temp_dir().join(format!("samava-apic-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("with-cover.mp3");
        let mut bytes = tag;
        bytes.extend_from_slice(include_bytes!("../tests/fixtures/tagged.mp3"));
        std::fs::write(&path, &bytes).expect("write mp3");
        let art = extract_cover(&path).expect("embedded APIC art");
        assert_eq!((art.width, art.height), (120, 90));
        assert!(art.average_rgb[0] > 220 && art.average_rgb[1] > 150);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn embedded_art_is_extracted_from_flac_and_m4a() {
        // Real ffmpeg-encoded fixtures (0.5 s sine + 90x90 PNG
        // attached picture): FLAC PICTURE block and MP4 covr atom.
        for (name, bytes) in [
            (
                "cover.flac",
                &include_bytes!("../tests/fixtures/cover.flac")[..],
            ),
            (
                "cover.m4a",
                &include_bytes!("../tests/fixtures/cover.m4a")[..],
            ),
        ] {
            let dir =
                std::env::temp_dir().join(format!("samava-{name}-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("temp dir");
            let path = dir.join(name);
            std::fs::write(&path, bytes).expect("write fixture");
            let art = extract_cover(&path).unwrap_or_else(|| panic!("embedded art in {name}"));
            assert_eq!((art.width, art.height), (90, 90), "{name}");
            assert!(art.average_rgb[1] > 150, "{name} avg {:?}", art.average_rgb);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn fifo_track_path_does_not_block_cover_worker() {
        // A track path replaced by a FIFO must fall through to
        // folder art, never block in File::open.
        let dir = std::env::temp_dir().join(format!("samava-fifo-cover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let fifo = dir.join("song.mp3");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if made {
            std::fs::write(dir.join("cover.png"), png_bytes(64, 64, [10, 200, 120]))
                .expect("cover");
            let art = extract_cover(&fifo).expect("folder art behind FIFO");
            assert_eq!((art.width, art.height), (64, 64));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exif_orientation_rotates_and_flips_cover() {
        // Build a JPEG with an EXIF APP1 segment (little-endian TIFF,
        // one IFD0 entry: Orientation) inserted right after SOI.
        fn jpeg_with_orientation(width: u32, height: u32, orientation: u16) -> Vec<u8> {
            // Left half red, right half blue, so flips are visible.
            let mut img = image::RgbImage::new(width, height);
            for (x, _y, pixel) in img.enumerate_pixels_mut() {
                *pixel = if x < width / 2 {
                    image::Rgb([220, 30, 30])
                } else {
                    image::Rgb([30, 30, 220])
                };
            }
            let mut jpeg = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(img)
                .write_to(&mut jpeg, image::ImageFormat::Jpeg)
                .expect("encode jpeg fixture");
            let jpeg = jpeg.into_inner();
            let mut tiff = Vec::new();
            tiff.extend_from_slice(b"II");
            tiff.extend_from_slice(&42u16.to_le_bytes());
            tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
            tiff.extend_from_slice(&1u16.to_le_bytes()); // one entry
            tiff.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation
            tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
            tiff.extend_from_slice(&1u32.to_le_bytes()); // count
            tiff.extend_from_slice(&orientation.to_le_bytes());
            tiff.extend_from_slice(&[0, 0]); // inline value padding
            tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
            let mut app1 = Vec::new();
            app1.extend_from_slice(b"Exif\0\0");
            app1.extend_from_slice(&tiff);
            let mut out = Vec::new();
            out.extend_from_slice(&jpeg[..2]); // SOI
            out.extend_from_slice(&[0xff, 0xe1]);
            out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
            out.extend_from_slice(&app1);
            out.extend_from_slice(&jpeg[2..]);
            out
        }
        // Orientation 6 (rotate 90 CW): dimensions swap.
        let art = decode_cover_bytes(&jpeg_with_orientation(40, 20, 6)).expect("rotated cover");
        assert_eq!((art.width, art.height), (20, 40));
        // Orientation 1 / absent: untouched.
        let art = decode_cover_bytes(&jpeg_with_orientation(40, 20, 1)).expect("plain cover");
        assert_eq!((art.width, art.height), (40, 20));
        // Orientation 2 (flip horizontal): red/blue halves swap sides.
        let art = decode_cover_bytes(&jpeg_with_orientation(40, 20, 2)).expect("flipped cover");
        assert_eq!((art.width, art.height), (40, 20));
        let left = &art.rgba[0..4];
        let right = &art.rgba[(39 * 4)..(39 * 4 + 4)];
        assert!(
            left[2] > left[0],
            "left should be blue after flip: {left:?}"
        );
        assert!(
            right[0] > right[2],
            "right should be red after flip: {right:?}"
        );
        // Malformed / truncated EXIF never panics and never hides art.
        let mut broken = jpeg_with_orientation(40, 20, 6);
        broken[12] = 0xff; // corrupt the TIFF magic area
        broken[13] = 0xff;
        assert!(decode_cover_bytes(&broken).is_some());
        for cut in [0, 2, 4, 10, 20, 30] {
            let _ = exif_orientation(&broken[..cut.min(broken.len())], image::ImageFormat::Jpeg);
            let _ = exif_orientation(&broken[..cut.min(broken.len())], image::ImageFormat::Png);
        }
        assert_eq!(
            exif_orientation(b"not an image", image::ImageFormat::Jpeg),
            None
        );
    }
}

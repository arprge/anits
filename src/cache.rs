//! On-disk library snapshots and bounded async cover-image caching.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io::Read;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use fast_image_resize::images::{Image as FirImage, ImageRef as FirImageRef};
use fast_image_resize::{
    FilterType as FirFilterType, PixelType as FirPixelType, ResizeAlg, ResizeOptions, Resizer,
    SrcCropping,
};
use lru::LruCache;
use ratatui::layout::{Rect, Size};
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;
use ratatui_image::{FontSize, Resize};
use rkyv::{Archive, Deserialize as RkyvDeserialize, Serialize as RkyvSerialize};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{Semaphore, mpsc};

use crate::domain::{
    AnimeSeason, BrowseBundle, BrowsePageInfos, LibraryCollection, MediaId, MediaType,
};

pub const SNAPSHOT_SCHEMA_VERSION: u32 = 3;
pub const BROWSE_SNAPSHOT_SCHEMA_VERSION: u32 = 3;
pub const BROWSE_CACHE_TTL_SECS: u64 = 15 * 60;
pub const BINARY_SNAPSHOT_MAGIC: &[u8; 8] = b"ANITSRK2";
pub const BINARY_SNAPSHOT_HEADER_LEN: usize = 32;
pub const SNAPSHOT_FLAG_RAW: u32 = 0;
pub const SNAPSHOT_FLAG_LZ4: u32 = 1;
pub const MAX_UNCOMPRESSED_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

thread_local! {
    static THREAD_RESIZER: RefCell<Resizer> = RefCell::new(Resizer::new());
}

const FAST_RESIZE_OPTIONS: ResizeOptions = ResizeOptions {
    algorithm: ResizeAlg::Convolution(FirFilterType::CatmullRom),
    cropping: SrcCropping::None,
    mul_div_alpha: true,
};

const DEFAULT_COVER_CACHE_CAPACITY: usize = 48;
const MAX_CONCURRENT_COVER_DOWNLOADS: usize = 6;
const MAX_CONCURRENT_COVER_DECODES: usize = 4;
const MAX_DISK_COVERS: usize = 500;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
pub enum CacheError {
    #[error("I/O error accessing {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to serialize binary library snapshot: {0}")]
    Binary(String),
    #[error("background snapshot task failed: {0}")]
    Join(#[from] tokio::task::JoinError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SnapshotMode {
    Raw,
    #[default]
    Lz4,
}

impl SnapshotMode {
    #[must_use]
    pub const fn flag(self) -> u32 {
        match self {
            Self::Raw => SNAPSHOT_FLAG_RAW,
            Self::Lz4 => SNAPSHOT_FLAG_LZ4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Archive, RkyvSerialize, RkyvDeserialize)]
pub struct LibrarySnapshot {
    pub version: u32,
    pub username: String,
    pub saved_at_unix: u64,
    pub library: LibraryCollection,
}

#[derive(Debug, Clone, Archive, RkyvSerialize, RkyvDeserialize)]
pub struct BrowseSnapshot {
    pub version: u32,
    pub media_type: MediaType,
    pub season: AnimeSeason,
    pub year: i32,
    pub saved_at_unix: u64,
    pub bundle: BrowseBundle,
    pub page_infos: BrowsePageInfos,
}

#[must_use]
pub fn browse_snapshot_path_for(cache_dir: &Path, media_type: MediaType) -> PathBuf {
    match media_type {
        MediaType::Anime => cache_dir.join("browse_anime.rkyv"),
        MediaType::Manga => cache_dir.join("browse_manga.rkyv"),
    }
}

#[must_use]
pub fn sanitize_username(username: &str) -> String {
    let trimmed = username.trim();
    if trimmed.is_empty() {
        return "default".to_owned();
    }

    let mut sanitized = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            sanitized.push(ch.to_ascii_lowercase());
        } else {
            sanitized.push('_');
        }
    }
    sanitized
}

#[must_use]
pub fn binary_snapshot_path_for(
    cache_dir: &Path,
    username: &str,
    media_type: MediaType,
) -> PathBuf {
    let user = sanitize_username(username);
    match media_type {
        MediaType::Anime => cache_dir.join(format!("library_{user}.rkyv")),
        MediaType::Manga => cache_dir.join(format!("library_{user}_manga.rkyv")),
    }
}

#[must_use]
pub fn binary_snapshot_path(cache_dir: &Path, username: &str) -> PathBuf {
    binary_snapshot_path_for(cache_dir, username, MediaType::Anime)
}

fn frame_binary_archive(
    version: u32,
    saved_at_unix: u64,
    archived: &[u8],
    mode: SnapshotMode,
) -> Vec<u8> {
    let compressed;
    let payload: &[u8] = match mode {
        SnapshotMode::Raw => archived,
        SnapshotMode::Lz4 => {
            compressed = lz4_flex::block::compress_prepend_size(archived);
            compressed.as_slice()
        },
    };

    let mut out = Vec::with_capacity(BINARY_SNAPSHOT_HEADER_LEN + payload.len());
    out.extend_from_slice(BINARY_SNAPSHOT_MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&mode.flag().to_le_bytes());
    out.extend_from_slice(&saved_at_unix.to_le_bytes());
    out.extend_from_slice(&[0u8; 8]);
    out.extend_from_slice(payload);
    out
}

/// Encodes `snapshot` into the 32-byte-aligned `ANITSRK2` binary format.
pub fn encode_binary_snapshot(
    snapshot: &LibrarySnapshot,
    mode: SnapshotMode,
) -> Result<Vec<u8>, CacheError> {
    let archived = rkyv::to_bytes::<rkyv::rancor::Error>(snapshot)
        .map_err(|e| CacheError::Binary(e.to_string()))?;
    Ok(frame_binary_archive(
        snapshot.version,
        snapshot.saved_at_unix,
        archived.as_slice(),
        mode,
    ))
}

enum AlignedArchiveBuffer {
    Framed(rkyv::util::AlignedVec),
    Payload(rkyv::util::AlignedVec),
}

impl AlignedArchiveBuffer {
    fn payload_slice(&self) -> &[u8] {
        match self {
            Self::Framed(buf) => &buf[BINARY_SNAPSHOT_HEADER_LEN..],
            Self::Payload(buf) => buf.as_slice(),
        }
    }
}

fn read_aligned_binary_archive(path: &Path, expected_version: u32) -> Option<AlignedArchiveBuffer> {
    let mut file = std::fs::File::open(path).ok()?;
    let file_len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if !(BINARY_SNAPSHOT_HEADER_LEN..=BINARY_SNAPSHOT_HEADER_LEN + MAX_UNCOMPRESSED_SNAPSHOT_BYTES)
        .contains(&file_len)
    {
        return None;
    }

    let mut framed = rkyv::util::AlignedVec::with_capacity(file_len);
    framed.resize(file_len, 0);
    file.read_exact(framed.as_mut_slice()).ok()?;

    let header = &framed[..BINARY_SNAPSHOT_HEADER_LEN];
    if &header[0..8] != BINARY_SNAPSHOT_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(header[8..12].try_into().ok()?);
    if version != expected_version {
        return None;
    }
    let flags = u32::from_le_bytes(header[12..16].try_into().ok()?);

    match flags {
        SNAPSHOT_FLAG_RAW => Some(AlignedArchiveBuffer::Framed(framed)),
        SNAPSHOT_FLAG_LZ4 => {
            let compressed = &framed[BINARY_SNAPSHOT_HEADER_LEN..];
            let (uncompressed_len, input) = lz4_flex::block::uncompressed_size(compressed).ok()?;
            if uncompressed_len > MAX_UNCOMPRESSED_SNAPSHOT_BYTES {
                return None;
            }
            let mut decompressed = rkyv::util::AlignedVec::with_capacity(uncompressed_len);
            decompressed.resize(uncompressed_len, 0);
            let written =
                lz4_flex::block::decompress_into(input, decompressed.as_mut_slice()).ok()?;
            if written != uncompressed_len {
                return None;
            }
            Some(AlignedArchiveBuffer::Payload(decompressed))
        },
        _ => None,
    }
}

fn access_verified_snapshot<'a>(
    buf: &'a AlignedArchiveBuffer,
    username: &str,
) -> Option<&'a ArchivedLibrarySnapshot> {
    let archived =
        rkyv::access::<ArchivedLibrarySnapshot, rkyv::rancor::Error>(buf.payload_slice()).ok()?;
    if archived.version.to_native() != SNAPSHOT_SCHEMA_VERSION
        || !archived.username.eq_ignore_ascii_case(username.trim())
    {
        return None;
    }
    Some(archived)
}

fn load_binary_snapshot_for(
    cache_dir: &Path,
    username: &str,
    media_type: MediaType,
) -> Option<LibrarySnapshot> {
    let path = binary_snapshot_path_for(cache_dir, username, media_type);
    let buf = read_aligned_binary_archive(&path, SNAPSHOT_SCHEMA_VERSION)?;
    let archived = access_verified_snapshot(&buf, username)?;
    rkyv::deserialize::<LibrarySnapshot, rkyv::rancor::Error>(archived).ok()
}

/// Validates the 32-byte `ANITSRK2` header and checks `saved_at_unix` without reading or
/// LZ4-decompressing the snapshot payload, returning `Some(is_fresh)` when the header is valid.
#[must_use]
pub fn peek_snapshot_freshness_for(
    cache_dir: &Path,
    username: &str,
    media_type: MediaType,
    now_unix: u64,
    window_secs: u64,
) -> Option<bool> {
    let path = binary_snapshot_path_for(cache_dir, username, media_type);
    let mut file = std::fs::File::open(&path).ok()?;
    let file_len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if !(BINARY_SNAPSHOT_HEADER_LEN..=BINARY_SNAPSHOT_HEADER_LEN + MAX_UNCOMPRESSED_SNAPSHOT_BYTES)
        .contains(&file_len)
    {
        return None;
    }

    let mut header = [0u8; BINARY_SNAPSHOT_HEADER_LEN];
    file.read_exact(&mut header).ok()?;
    if &header[0..8] != BINARY_SNAPSHOT_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(header[8..12].try_into().ok()?);
    if version != SNAPSHOT_SCHEMA_VERSION {
        return None;
    }
    let flags = u32::from_le_bytes(header[12..16].try_into().ok()?);
    if !matches!(flags, SNAPSHOT_FLAG_RAW | SNAPSHOT_FLAG_LZ4) {
        return None;
    }
    let saved_at = u64::from_le_bytes(header[16..24].try_into().ok()?);
    Some(now_unix >= saved_at && (now_unix - saved_at) < window_secs)
}

/// Validates browse disk snapshot via `rkyv::access` and checks media type + anime season before deserializing.
#[must_use]
pub fn load_browse_snapshot(
    cache_dir: &Path,
    media_type: MediaType,
    season: AnimeSeason,
    year: i32,
) -> Option<BrowseSnapshot> {
    let path = browse_snapshot_path_for(cache_dir, media_type);
    let buf = read_aligned_binary_archive(&path, BROWSE_SNAPSHOT_SCHEMA_VERSION)?;
    let archived =
        rkyv::access::<ArchivedBrowseSnapshot, rkyv::rancor::Error>(buf.payload_slice()).ok()?;
    if archived.version.to_native() != BROWSE_SNAPSHOT_SCHEMA_VERSION {
        return None;
    }
    let archived_mt =
        rkyv::deserialize::<MediaType, rkyv::rancor::Error>(&archived.media_type).ok()?;
    if archived_mt != media_type {
        return None;
    }
    if media_type == MediaType::Anime {
        let archived_season =
            rkyv::deserialize::<AnimeSeason, rkyv::rancor::Error>(&archived.season).ok()?;
        if archived_season != season || archived.year.to_native() != year {
            return None;
        }
    }
    rkyv::deserialize::<BrowseSnapshot, rkyv::rancor::Error>(archived).ok()
}

pub async fn save_browse_snapshot(
    cache_dir: PathBuf,
    media_type: MediaType,
    season: AnimeSeason,
    year: i32,
    bundle: BrowseBundle,
    page_infos: BrowsePageInfos,
) -> Result<(), CacheError> {
    tokio::fs::create_dir_all(&cache_dir)
        .await
        .map_err(|source| CacheError::Io {
            path: cache_dir.clone(),
            source,
        })?;

    let dest = browse_snapshot_path_for(&cache_dir, media_type);
    let saved_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let snapshot = BrowseSnapshot {
        version: BROWSE_SNAPSHOT_SCHEMA_VERSION,
        media_type,
        season,
        year,
        saved_at_unix,
        bundle,
        page_infos,
    };
    let prefix = match media_type {
        MediaType::Anime => "browse_anime",
        MediaType::Manga => "browse_manga",
    };
    let bytes = tokio::task::spawn_blocking(move || {
        let archived = rkyv::to_bytes::<rkyv::rancor::Error>(&snapshot)
            .map_err(|e| CacheError::Binary(e.to_string()))?;
        Ok::<_, CacheError>(frame_binary_archive(
            snapshot.version,
            snapshot.saved_at_unix,
            archived.as_slice(),
            SnapshotMode::Lz4,
        ))
    })
    .await??;
    write_file_atomic(&cache_dir, &dest, prefix, &bytes).await?;
    Ok(())
}

/// Validates `.rkyv` header + `archived.username` via `rkyv::access` without deserializing
/// `LibraryCollection` or rebuilding search indexes, returning `Some(is_fresh)` when valid.
#[must_use]
pub fn peek_snapshot_freshness(
    cache_dir: &Path,
    username: &str,
    now_unix: u64,
    window_secs: u64,
) -> Option<bool> {
    peek_snapshot_freshness_for(cache_dir, username, MediaType::Anime, now_unix, window_secs)
}

/// Returns `None` if the snapshot is missing, unreadable, corrupt, has a mismatched schema
/// version, or belongs to a different username.
#[must_use]
pub fn load_library_snapshot_for(
    cache_dir: &Path,
    username: &str,
    media_type: MediaType,
) -> Option<LibrarySnapshot> {
    load_binary_snapshot_for(cache_dir, username, media_type)
}

/// Returns `None` if the snapshot is missing, unreadable, corrupt, has a mismatched schema
/// version, or belongs to a different username.
#[must_use]
pub fn load_library_snapshot(cache_dir: &Path, username: &str) -> Option<LibrarySnapshot> {
    load_library_snapshot_for(cache_dir, username, MediaType::Anime)
}

pub async fn save_library_snapshot_for(
    cache_dir: PathBuf,
    username: String,
    media_type: MediaType,
    library: LibraryCollection,
) -> Result<(), CacheError> {
    save_library_snapshot_with_mode_for(
        cache_dir,
        username,
        media_type,
        library,
        SnapshotMode::default(),
    )
    .await
}

pub async fn save_library_snapshot(
    cache_dir: PathBuf,
    username: String,
    library: LibraryCollection,
) -> Result<(), CacheError> {
    save_library_snapshot_for(cache_dir, username, MediaType::Anime, library).await
}

pub async fn save_library_snapshot_with_mode_for(
    cache_dir: PathBuf,
    username: String,
    media_type: MediaType,
    library: LibraryCollection,
    mode: SnapshotMode,
) -> Result<(), CacheError> {
    tokio::fs::create_dir_all(&cache_dir)
        .await
        .map_err(|source| CacheError::Io {
            path: cache_dir.clone(),
            source,
        })?;

    let dest = binary_snapshot_path_for(&cache_dir, &username, media_type);
    let saved_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let snapshot = LibrarySnapshot {
        version: SNAPSHOT_SCHEMA_VERSION,
        username: username.trim().to_owned(),
        saved_at_unix,
        library,
    };

    let prefix = match media_type {
        MediaType::Anime => "library",
        MediaType::Manga => "library_manga",
    };
    let bytes =
        tokio::task::spawn_blocking(move || encode_binary_snapshot(&snapshot, mode)).await??;
    write_file_atomic(&cache_dir, &dest, prefix, &bytes).await?;
    Ok(())
}

pub async fn save_library_snapshot_with_mode(
    cache_dir: PathBuf,
    username: String,
    library: LibraryCollection,
    mode: SnapshotMode,
) -> Result<(), CacheError> {
    save_library_snapshot_with_mode_for(cache_dir, username, MediaType::Anime, library, mode).await
}

pub fn remove_library_snapshot_for(cache_dir: &Path, username: &str, media_type: MediaType) {
    let _ = std::fs::remove_file(binary_snapshot_path_for(cache_dir, username, media_type));
}

pub fn remove_library_snapshot(cache_dir: &Path, username: &str) {
    remove_library_snapshot_for(cache_dir, username, MediaType::Anime);
    remove_library_snapshot_for(cache_dir, username, MediaType::Manga);
}

/// Stateful cover-image protocol backed by SIMD-accelerated `fast_image_resize`.
///
/// Retains the decoded RGBA8 cover bitmap and encodes a terminal-specific
/// [`ratatui_image::protocol::Protocol`] for the requested cell dimensions using
/// SIMD convolution with premultiplied alpha instead of `image`'s scalar resizer.
pub struct CoverProtocol {
    source: Arc<image::RgbaImage>,
    picker: Picker,
    encoded: Option<Protocol>,
}

impl CoverProtocol {
    #[must_use]
    pub fn new(image: image::DynamicImage, picker: Picker) -> Self {
        Self {
            source: Arc::new(image.into_rgba8()),
            picker,
            encoded: None,
        }
    }

    #[must_use]
    pub fn size_for(&self, max_area: Size) -> Size {
        if max_area.width == 0 || max_area.height == 0 {
            return Size::ZERO;
        }
        let (src_w, src_h) = (self.source.width(), self.source.height());
        let font_size = self.picker.font_size();
        if src_w == 0 || src_h == 0 || font_size.width == 0 || font_size.height == 0 {
            return Size::ZERO;
        }
        let max_px_w = u32::from(max_area.width) * u32::from(font_size.width);
        let max_px_h = u32::from(max_area.height) * u32::from(font_size.height);
        let (fit_w, fit_h) = fit_area_proportionally(src_w, src_h, max_px_w, max_px_h);
        round_pixel_size_to_cells(fit_w, fit_h, font_size)
    }

    #[must_use]
    pub fn needs_resize(&self, target_area: Size) -> Option<Size> {
        let fitted = self.size_for(target_area);
        if fitted.width == 0 || fitted.height == 0 {
            return None;
        }
        if self.encoded.as_ref().map(Protocol::size) == Some(fitted) {
            None
        } else {
            Some(fitted)
        }
    }

    pub fn resize_encode(&mut self, target_size: Size) {
        if target_size.width == 0 || target_size.height == 0 {
            return;
        }
        let font_size = self.picker.font_size();
        if font_size.width == 0 || font_size.height == 0 {
            return;
        }
        let resized = resize_and_pad_for_cells(&self.source, font_size, target_size);
        let dyn_img = image::DynamicImage::ImageRgba8(resized);
        if let Ok(proto) = self
            .picker
            .new_protocol(dyn_img, target_size, Resize::Fit(None))
        {
            self.encoded = Some(proto);
        }
    }

    #[must_use]
    pub fn protocol(&self) -> Option<&Protocol> {
        self.encoded.as_ref()
    }
}

/// Resizes an RGBA8 image to `(dst_w, dst_h)` using `fast_image_resize` SIMD convolution
/// (AVX2 / SSE4.1 / NEON / WASM SIMD128) with premultiplied alpha and a thread-local
/// scratch buffer.
#[must_use]
#[allow(clippy::expect_used)]
pub fn fast_resize_rgba8(src: &image::RgbaImage, dst_w: u32, dst_h: u32) -> image::RgbaImage {
    if dst_w == 0 || dst_h == 0 || src.width() == 0 || src.height() == 0 {
        return image::RgbaImage::new(dst_w, dst_h);
    }
    if src.width() == dst_w && src.height() == dst_h {
        return src.clone();
    }
    let Ok(src_view) =
        FirImageRef::new(src.width(), src.height(), src.as_raw(), FirPixelType::U8x4)
    else {
        return image::RgbaImage::new(dst_w, dst_h);
    };
    let mut dst_image = FirImage::new(dst_w, dst_h, FirPixelType::U8x4);
    THREAD_RESIZER.with_borrow_mut(|resizer| {
        let _ = resizer.resize(&src_view, &mut dst_image, Some(&FAST_RESIZE_OPTIONS));
    });
    image::RgbaImage::from_raw(dst_w, dst_h, dst_image.into_vec())
        .expect("fast_image_resize RGBA buffer matches target dimensions")
}

#[allow(clippy::expect_used)]
fn resize_and_pad_for_cells(
    src: &image::RgbaImage,
    font_size: FontSize,
    target_size: Size,
) -> image::RgbaImage {
    let canvas_w = u32::from(target_size.width) * u32::from(font_size.width);
    let canvas_h = u32::from(target_size.height) * u32::from(font_size.height);
    let (fit_w, fit_h) = fit_area_proportionally(src.width(), src.height(), canvas_w, canvas_h);
    let resized = fast_resize_rgba8(src, fit_w, fit_h);
    if fit_w == canvas_w && fit_h == canvas_h {
        return resized;
    }
    let mut canvas = vec![0u8; (canvas_w as usize) * (canvas_h as usize) * 4];
    let src_row_bytes = (fit_w as usize) * 4;
    let dst_row_bytes = (canvas_w as usize) * 4;
    for (dst_row, src_row) in canvas
        .chunks_exact_mut(dst_row_bytes)
        .zip(resized.as_raw().chunks_exact(src_row_bytes))
    {
        dst_row[..src_row_bytes].copy_from_slice(src_row);
    }
    image::RgbaImage::from_raw(canvas_w, canvas_h, canvas)
        .expect("allocated RGBA canvas matches dimensions")
}

fn fit_area_proportionally(width: u32, height: u32, nwidth: u32, nheight: u32) -> (u32, u32) {
    if width == 0 || height == 0 || nwidth == 0 || nheight == 0 {
        return (0, 0);
    }
    let wratio = f64::from(nwidth) / f64::from(width);
    let hratio = f64::from(nheight) / f64::from(height);
    let ratio = wratio.min(hratio);
    let nw = (f64::from(width) * ratio)
        .round()
        .clamp(1.0, f64::from(nwidth)) as u32;
    let nh = (f64::from(height) * ratio)
        .round()
        .clamp(1.0, f64::from(nheight)) as u32;
    (nw, nh)
}

fn round_pixel_size_to_cells(img_width: u32, img_height: u32, font_size: FontSize) -> Size {
    let width = (img_width as f32 / f32::from(font_size.width)).ceil() as u16;
    let height = (img_height as f32 / f32::from(font_size.height)).ceil() as u16;
    Size::new(width, height)
}

pub struct CoverLoaded {
    pub media_id: MediaId,
    pub result: Result<CoverProtocol, String>,
    pub accent: Option<[u8; 3]>,
}

struct CoverCacheEntry {
    proto: CoverProtocol,
    accent: Option<[u8; 3]>,
}

pub struct CoverCache {
    entries: LruCache<MediaId, CoverCacheEntry>,
    in_flight: HashSet<MediaId>,
    failed: HashSet<MediaId>,
}

impl Default for CoverCache {
    fn default() -> Self {
        Self::new(DEFAULT_COVER_CACHE_CAPACITY)
    }
}

impl CoverCache {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = NonZeroUsize::new(capacity).unwrap_or(NonZeroUsize::MIN);
        Self {
            entries: LruCache::new(cap),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
        }
    }

    pub fn get_mut(&mut self, id: MediaId) -> Option<&mut CoverProtocol> {
        self.entries.get_mut(&id).map(|entry| &mut entry.proto)
    }

    /// Returns the exact cell dimensions that this cover will render into
    /// inside `max_area`, accounting for both the image's aspect ratio and the terminal's
    /// actual font cell size. Returns `None` if the cover is not yet decoded in cache.
    #[must_use]
    pub fn fitted_size(&self, id: MediaId, max_area: Rect) -> Option<(u16, u16)> {
        if max_area.width == 0 || max_area.height == 0 {
            return None;
        }
        let entry = self.entries.peek(&id)?;
        let size = entry.proto.size_for(max_area.into());
        (size.width > 0 && size.height > 0).then_some((size.width, size.height))
    }

    #[must_use]
    pub fn get_accent(&self, id: MediaId) -> Option<[u8; 3]> {
        self.entries.peek(&id).and_then(|entry| entry.accent)
    }

    pub fn take(&mut self, id: MediaId) -> Option<CoverProtocol> {
        self.entries.pop(&id).map(|entry| entry.proto)
    }

    pub fn insert(&mut self, id: MediaId, proto: CoverProtocol) {
        self.insert_with_accent(id, proto, None);
    }

    pub fn insert_with_accent(
        &mut self,
        id: MediaId,
        proto: CoverProtocol,
        accent: Option<[u8; 3]>,
    ) {
        self.in_flight.remove(&id);
        self.failed.remove(&id);
        self.entries.put(id, CoverCacheEntry { proto, accent });
    }

    pub fn try_mark_in_flight(&mut self, id: MediaId) -> bool {
        if self.entries.contains(&id) || self.in_flight.contains(&id) || self.failed.contains(&id) {
            return false;
        }
        self.in_flight.insert(id);
        true
    }

    pub fn mark_failed(&mut self, id: MediaId) {
        self.in_flight.remove(&id);
        self.failed.insert(id);
    }

    pub fn clear_failures(&mut self) {
        self.failed.clear();
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.in_flight.clear();
        self.failed.clear();
    }

    #[cfg(test)]
    #[must_use]
    pub fn contains(&self, id: MediaId) -> bool {
        self.entries.contains(&id)
    }

    #[must_use]
    pub fn is_loading(&self, id: MediaId) -> bool {
        self.in_flight.contains(&id)
    }

    #[must_use]
    pub fn is_failed(&self, id: MediaId) -> bool {
        self.failed.contains(&id)
    }
}

#[derive(Clone)]
pub struct CoverLoader {
    http: Arc<RwLock<reqwest::Client>>,
    covers_dir: PathBuf,
    picker: Picker,
    semaphore: Arc<Semaphore>,
    decode_semaphore: Arc<Semaphore>,
}

impl CoverLoader {
    #[must_use]
    pub fn new(http: reqwest::Client, covers_dir: PathBuf, picker: Picker) -> Self {
        Self::with_shared_http(Arc::new(RwLock::new(http)), covers_dir, picker)
    }

    #[must_use]
    pub(crate) fn with_shared_http(
        http: Arc<RwLock<reqwest::Client>>,
        covers_dir: PathBuf,
        picker: Picker,
    ) -> Self {
        Self {
            http,
            covers_dir,
            picker,
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_COVER_DOWNLOADS)),
            decode_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_COVER_DECODES)),
        }
    }

    /// Returns the disk cache path for `media_id`'s cover bytes keyed by `url`.
    #[must_use]
    pub fn cover_path(&self, media_id: MediaId, url: &str) -> PathBuf {
        self.covers_dir.join(cover_filename(media_id, url))
    }

    pub fn request_cover(
        &self,
        media_id: MediaId,
        url: String,
        target_area: Rect,
        tx: mpsc::UnboundedSender<CoverLoaded>,
    ) {
        let http = Arc::clone(&self.http);
        let covers_dir = self.covers_dir.clone();
        let disk_path = self.cover_path(media_id, &url);
        let picker = self.picker.clone();
        let semaphore = Arc::clone(&self.semaphore);
        let decode_semaphore = Arc::clone(&self.decode_semaphore);

        tokio::spawn(async move {
            let (result, accent) = load_or_fetch_cover(
                http,
                covers_dir,
                disk_path,
                picker,
                semaphore,
                decode_semaphore,
                url,
                target_area,
            )
            .await;
            let _ = tx.send(CoverLoaded {
                media_id,
                result,
                accent,
            });
        });
    }

    pub fn reencode_cover(
        media_id: MediaId,
        mut proto: CoverProtocol,
        target_area: Rect,
        tx: mpsc::UnboundedSender<CoverLoaded>,
    ) {
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                pre_encode_protocol(&mut proto, target_area);
                proto
            })
            .await
            .map_err(|e| format!("cover resize task failed: {e}"));

            let _ = tx.send(CoverLoaded {
                media_id,
                result,
                accent: None,
            });
        });
    }
}

/// Returns the deterministic disk filename for `media_id` and `url` (`<id>_<url_hash>.img`).
#[must_use]
pub fn cover_filename(media_id: MediaId, url: &str) -> String {
    format!("{}_{:016x}.img", media_id.get(), hash_cover_url(url))
}

/// Removes orphaned/stale `.img` covers not in `active_filenames` and caps disk cache size.
pub async fn prune_cover_cache(covers_dir: &Path, active_filenames: &HashSet<String>) {
    prune_cover_cache_with_limit(covers_dir, active_filenames, MAX_DISK_COVERS).await;
}

async fn prune_cover_cache_with_limit(
    covers_dir: &Path,
    active_filenames: &HashSet<String>,
    max_files: usize,
) {
    let Ok(mut entries) = tokio::fs::read_dir(covers_dir).await else {
        return;
    };

    let mut kept: Vec<(PathBuf, SystemTime)> = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        if !Path::new(&name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("img"))
        {
            continue;
        }
        if !active_filenames.contains(&name) {
            let _ = tokio::fs::remove_file(&path).await;
            continue;
        }
        let modified = entry
            .metadata()
            .await
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        kept.push((path, modified));
    }

    if kept.len() > max_files {
        kept.sort_by_key(|(_, modified)| *modified);
        let excess = kept.len() - max_files;
        for (path, _) in kept.into_iter().take(excess) {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
}

fn hash_cover_url(url: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn refresh_http_client(shared_http: &Arc<RwLock<reqwest::Client>>) {
    if let Ok(fresh) = crate::api::build_http_client() {
        *shared_http
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = fresh;
    }
}

async fn download_cover_bytes(
    shared_http: &Arc<RwLock<reqwest::Client>>,
    url: &str,
) -> Result<Vec<u8>, String> {
    for attempt in 0..2 {
        let http = shared_http
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let response = match http.get(url).send().await {
            Ok(resp) => resp,
            Err(e) => {
                refresh_http_client(shared_http);
                if attempt == 0 {
                    continue;
                }
                return Err(format!("cover download failed: {e}"));
            },
        };
        let status = response.status();
        if !status.is_success() {
            return Err(format!("cover download returned HTTP {status}"));
        }
        match response.bytes().await {
            Ok(bytes) => return Ok(bytes.to_vec()),
            Err(e) => {
                refresh_http_client(shared_http);
                if attempt == 0 {
                    continue;
                }
                return Err(format!("cover response read failed: {e}"));
            },
        }
    }
    Err("cover download failed".to_owned())
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal helper coordinates HTTP, disk cache, and bounded decode semaphores"
)]
async fn load_or_fetch_cover(
    http: Arc<RwLock<reqwest::Client>>,
    covers_dir: PathBuf,
    disk_path: PathBuf,
    picker: Picker,
    semaphore: Arc<Semaphore>,
    decode_semaphore: Arc<Semaphore>,
    url: String,
    target_area: Rect,
) -> (Result<CoverProtocol, String>, Option<[u8; 3]>) {
    {
        let Ok(decode_permit) = Arc::clone(&decode_semaphore).acquire_owned().await else {
            return (Err("cover decode semaphore closed".to_owned()), None);
        };
        if let Ok(disk_bytes) = tokio::fs::read(&disk_path).await
            && !disk_bytes.is_empty()
        {
            match decode_and_encode(disk_bytes, picker.clone(), target_area).await {
                Ok((proto, accent)) => return (Ok(proto), accent),
                Err(_) => {
                    // Corrupt cached image: delete it and fall back to one fresh download.
                    let _ = tokio::fs::remove_file(&disk_path).await;
                },
            }
        }
        drop(decode_permit);
    }

    let Ok(permit) = semaphore.acquire_owned().await else {
        return (Err("cover semaphore closed".to_owned()), None);
    };

    let body = match download_cover_bytes(&http, &url).await {
        Ok(bytes) => bytes,
        Err(e) => return (Err(e), None),
    };
    // Release network concurrency slot before blocking decode or disk I/O.
    drop(permit);

    if body.is_empty() {
        return (Err("cover download returned empty body".to_owned()), None);
    }

    let Ok(decode_permit) = decode_semaphore.acquire_owned().await else {
        return (Err("cover decode semaphore closed".to_owned()), None);
    };
    let decoded = decode_and_encode(body.clone(), picker, target_area).await;
    drop(decode_permit);
    match decoded {
        Ok((proto, accent)) => {
            let _ = write_file_atomic(&covers_dir, &disk_path, "cover", body.as_ref()).await;
            (Ok(proto), accent)
        },
        Err(e) => (Err(e), None),
    }
}

async fn decode_and_encode<B>(
    bytes: B,
    picker: Picker,
    target_area: Rect,
) -> Result<(CoverProtocol, Option<[u8; 3]>), String>
where
    B: AsRef<[u8]> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let img = image::load_from_memory(bytes.as_ref())
            .map_err(|e| format!("image decode failed: {e}"))?;
        let accent = crate::color::extract_cover_accent(&img);
        let img = pad_cover_vertical(normalize_cover_aspect(img));
        let mut proto = CoverProtocol::new(img, picker);
        pre_encode_protocol(&mut proto, target_area);
        Ok((proto, accent))
    })
    .await
    .map_err(|e| format!("cover decode task failed: {e}"))?
}

/// Center-crops a decoded cover to a uniform 2:3 portrait aspect ratio (like CSS
/// `object-fit: cover`) so posters with slightly different source dimensions fill
/// carousel cards and spotlight frames at identical heights with no uneven gaps.
#[must_use]
pub fn normalize_cover_aspect(img: image::DynamicImage) -> image::DynamicImage {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return img;
    }
    let lhs = u64::from(w) * 3;
    let rhs = u64::from(h) * 2;
    if lhs > rhs {
        let crop_w = ((u64::from(h) * 2) / 3).max(1) as u32;
        if crop_w < w {
            let x = (w - crop_w) / 2;
            return img.crop_imm(x, 0, crop_w, h);
        }
    } else if lhs < rhs {
        let crop_h = ((u64::from(w) * 3) / 2).max(1) as u32;
        if crop_h < h {
            let y = (h - crop_h) / 2;
            return img.crop_imm(0, y, w, crop_h);
        }
    }
    img
}

/// Adds subtle transparent vertical padding (~2% top and bottom) to a decoded cover
/// so terminal image protocols show a crisp sub-cell margin without creating a visible gap.
#[must_use]
pub fn pad_cover_vertical(img: image::DynamicImage) -> image::DynamicImage {
    let (w, h) = (img.width(), img.height());
    let pad_y = h / 50;
    if w == 0 || h == 0 || pad_y == 0 {
        return img;
    }
    let Some(new_h) = pad_y.checked_mul(2).and_then(|p| h.checked_add(p)) else {
        return img;
    };
    let Some(row_bytes) = (w as usize).checked_mul(4) else {
        return img;
    };
    let Some(total_bytes) = row_bytes.checked_mul(new_h as usize) else {
        return img;
    };

    let mut buf = vec![0u8; total_bytes];
    let top_offset = (pad_y as usize) * row_bytes;
    let copy_rows = |src: &[u8], dst: &mut [u8]| {
        for (dst_row, src_row) in dst
            .chunks_exact_mut(row_bytes)
            .zip(src.chunks_exact(row_bytes))
        {
            dst_row.copy_from_slice(src_row);
        }
    };

    if let Some(rgba) = img.as_rgba8() {
        let src = rgba.as_raw();
        if let Some(dst) = buf.get_mut(top_offset..top_offset + src.len()) {
            copy_rows(src, dst);
        }
    } else {
        let rgba = img.to_rgba8();
        let src = rgba.as_raw();
        if let Some(dst) = buf.get_mut(top_offset..top_offset + src.len()) {
            copy_rows(src, dst);
        }
    }

    #[allow(clippy::expect_used)]
    let canvas = image::RgbaImage::from_raw(w, new_h, buf)
        .expect("allocated RGBA buffer matches dimensions");
    image::DynamicImage::ImageRgba8(canvas)
}

fn pre_encode_protocol(proto: &mut CoverProtocol, target_area: Rect) {
    if target_area.width > 0
        && target_area.height > 0
        && let Some(rect) = proto.needs_resize(target_area.into())
    {
        proto.resize_encode(rect);
    }
}

fn unique_temp_path(dir: &Path, prefix: &str) -> PathBuf {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    dir.join(format!(
        ".{prefix}.tmp.{}.{nanos}.{seq}",
        std::process::id()
    ))
}

async fn write_file_atomic(
    dir: &Path,
    dest: &Path,
    prefix: &str,
    bytes: &[u8],
) -> Result<(), CacheError> {
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|source| CacheError::Io {
            path: dir.to_path_buf(),
            source,
        })?;

    let tmp = unique_temp_path(dir, prefix);
    if let Err(source) = tokio::fs::write(&tmp, bytes).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(CacheError::Io { path: tmp, source });
    }
    if let Err(source) = tokio::fs::rename(&tmp, dest).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(CacheError::Io {
            path: dest.to_path_buf(),
            source,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::num::NonZeroU32;

    use image::{DynamicImage, ImageBuffer, ImageFormat, Rgba};

    use super::*;
    use crate::domain::{AnimeItem, EntryId, LibraryEntry, LibraryStatus, Point3Score};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "anits_cache_test_{label}_{}_{nanos}_{seq}",
            std::process::id()
        ))
    }

    fn media_id(raw: u32) -> MediaId {
        MediaId(NonZeroU32::new(raw).expect("non-zero media id"))
    }

    fn sample_library() -> LibraryCollection {
        let item = AnimeItem::new(
            media_id(42),
            "Frieren: Beyond Journey's End".to_owned(),
            Some("Sousou no Frieren".to_owned()),
            Some(28),
            "FINISHED".to_owned(),
            Some(91),
            vec!["Adventure".to_owned(), "Drama".to_owned()],
            "An elf mage journeys onward.".to_owned(),
            Some("https://example.com/cover.png".to_owned()),
            Some("https://anilist.co/anime/154587".to_owned()),
            LibraryEntry {
                id: NonZeroU32::new(1001).map(EntryId),
                status: LibraryStatus::Watching,
                progress: 12,
                score: Some(Point3Score::Happy.as_score_raw()),
            },
        )
        .with_next_airing(crate::domain::NextAiringEpisode::new(14, 1_732_888_800));
        let mut map = HashMap::new();
        map.insert(LibraryStatus::Watching, vec![item]);
        LibraryCollection::from_lists(map)
    }

    fn test_picker() -> Picker {
        Picker::halfblocks()
    }

    fn dummy_protocol() -> CoverProtocol {
        let img =
            DynamicImage::ImageRgba8(ImageBuffer::from_pixel(4, 4, Rgba([200, 100, 50, 255])));
        CoverProtocol::new(img, test_picker())
    }

    fn tiny_png_bytes() -> Vec<u8> {
        let img =
            DynamicImage::ImageRgba8(ImageBuffer::from_pixel(8, 12, Rgba([120, 180, 240, 255])));
        let mut cursor = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cursor, ImageFormat::Png)
            .expect("encode PNG");
        cursor.into_inner()
    }

    #[test]
    fn sanitize_username_prevents_unsafe_paths_and_handles_empty() {
        assert_eq!(sanitize_username(""), "default");
        assert_eq!(sanitize_username("   "), "default");
        assert_eq!(sanitize_username("Nkaet"), "nkaet");
        assert_eq!(sanitize_username("User_Name-1"), "user_name-1");
        assert_eq!(sanitize_username("../../etc/passwd"), "______etc_passwd");
        assert_eq!(sanitize_username("foo\\bar/baz.qux"), "foo_bar_baz_qux");
        assert_eq!(sanitize_username("Alice Bob"), "alice_bob");
        assert_eq!(sanitize_username(" . "), "_");
    }

    #[tokio::test]
    async fn snapshot_roundtrip_rebuilds_search_haystack_and_remove_cleans_up() {
        let dir = unique_temp_dir("roundtrip");
        let library = sample_library();

        std::fs::create_dir_all(&dir).expect("create cache dir");

        save_library_snapshot(dir.clone(), "Alice".to_owned(), library.clone())
            .await
            .expect("save snapshot");

        let binary_path = binary_snapshot_path(&dir, "Alice");
        assert!(binary_path.exists());

        let loaded = load_library_snapshot(&dir, "alice").expect("load .rkyv snapshot");
        assert_eq!(loaded.version, SNAPSHOT_SCHEMA_VERSION);
        assert_eq!(loaded.username, "Alice");
        assert_eq!(loaded.library, library);

        let item = loaded
            .library
            .get(media_id(42))
            .expect("item exists after reload");
        assert!(item.matches_filter("frieren"));
        assert!(item.matches_filter("SOUSOU"));
        assert!(item.matches_filter("adventure"));
        assert!(!item.matches_filter("mecha"));
        assert_eq!(
            item.next_airing,
            crate::domain::NextAiringEpisode::new(14, 1_732_888_800)
        );

        // Verify raw mode (`flags = 0`) also roundtrips cleanly.
        save_library_snapshot_with_mode(
            dir.clone(),
            "Alice".to_owned(),
            library.clone(),
            SnapshotMode::Raw,
        )
        .await
        .expect("save raw snapshot");
        let raw_bytes = std::fs::read(&binary_path).expect("read raw .rkyv");
        assert_eq!(&raw_bytes[0..8], BINARY_SNAPSHOT_MAGIC);
        assert_eq!(
            u32::from_le_bytes(raw_bytes[12..16].try_into().unwrap()),
            SNAPSHOT_FLAG_RAW
        );
        let raw_loaded = load_library_snapshot(&dir, "Alice").expect("load raw .rkyv snapshot");
        assert_eq!(raw_loaded.library, library);
        assert!(
            raw_loaded
                .library
                .get(media_id(42))
                .expect("item")
                .matches_filter("sousou")
        );

        remove_library_snapshot(&dir, "Alice");
        assert!(!binary_path.exists());
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn snapshot_rejects_schema_version_and_username_mismatch() {
        let dir = unique_temp_dir("mismatch");
        let library = sample_library();

        save_library_snapshot(dir.clone(), "Alice".to_owned(), library.clone())
            .await
            .expect("save snapshot");

        let bin_path = binary_snapshot_path(&dir, "Alice");
        assert!(load_library_snapshot(&dir, "Bob").is_none());

        // Username mismatch inside .rkyv archive
        let mut wrong_user = load_library_snapshot(&dir, "Alice").expect("load valid");
        wrong_user.username = "Charlie".to_owned();
        let wrong_user_bytes =
            encode_binary_snapshot(&wrong_user, SnapshotMode::Lz4).expect("encode wrong user");
        std::fs::write(&bin_path, wrong_user_bytes).expect("write wrong user .rkyv");
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        // Version mismatch in header + archive
        let mut wrong_ver = wrong_user;
        wrong_ver.username = "Alice".to_owned();
        wrong_ver.version = SNAPSHOT_SCHEMA_VERSION + 1;
        let wrong_ver_bytes =
            encode_binary_snapshot(&wrong_ver, SnapshotMode::Raw).expect("encode wrong ver");
        std::fs::write(&bin_path, wrong_ver_bytes).expect("write wrong ver .rkyv");
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn binary_snapshot_rejects_corruption() {
        let dir = unique_temp_dir("corrupt_rkyv");
        let library = sample_library();
        std::fs::create_dir_all(&dir).expect("create dir");

        let valid_snap = LibrarySnapshot {
            version: SNAPSHOT_SCHEMA_VERSION,
            username: "Alice".to_owned(),
            saved_at_unix: 1_700_000_000,
            library,
        };
        let bin_path = binary_snapshot_path(&dir, "Alice");

        // 1. Bad magic rejected
        let mut raw_bytes =
            encode_binary_snapshot(&valid_snap, SnapshotMode::Raw).expect("encode raw");
        let mut bad_magic = raw_bytes.clone();
        bad_magic[0..4].copy_from_slice(b"NOPE");
        std::fs::write(&bin_path, &bad_magic).expect("write bad magic");
        assert!(peek_snapshot_freshness(&dir, "Alice", 1_700_000_001, 10).is_none());
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        // 2. Truncated header / payload rejected
        std::fs::write(&bin_path, &raw_bytes[..16]).expect("write short header");
        assert!(peek_snapshot_freshness(&dir, "Alice", 1_700_000_001, 10).is_none());
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        std::fs::write(&bin_path, &raw_bytes[..raw_bytes.len() - 8]).expect("write truncated body");
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        // 3. Unknown flags rejected
        let mut bad_flags = raw_bytes.clone();
        bad_flags[12..16].copy_from_slice(&99u32.to_le_bytes());
        std::fs::write(&bin_path, &bad_flags).expect("write bad flags");
        assert!(peek_snapshot_freshness(&dir, "Alice", 1_700_000_001, 10).is_none());
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        // 4. Oversized LZ4 length prefix (> 64 MiB) rejected without large allocation
        let mut oversized_lz4 =
            encode_binary_snapshot(&valid_snap, SnapshotMode::Lz4).expect("encode lz4");
        let huge_len: u32 = (MAX_UNCOMPRESSED_SNAPSHOT_BYTES as u32) + 1024;
        oversized_lz4[BINARY_SNAPSHOT_HEADER_LEN..BINARY_SNAPSHOT_HEADER_LEN + 4]
            .copy_from_slice(&huge_len.to_le_bytes());
        std::fs::write(&bin_path, &oversized_lz4).expect("write oversized lz4");
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        // 5. Bytecheck corruption inside raw rkyv payload rejected safely
        let last = raw_bytes.len() - 1;
        raw_bytes[last] ^= 0xFF;
        for b in &mut raw_bytes[BINARY_SNAPSHOT_HEADER_LEN..] {
            *b = 0xFF;
        }
        std::fs::write(&bin_path, &raw_bytes).expect("write corrupt rkyv payload");
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn peek_snapshot_freshness_checks_raw_and_lz4_without_deserializing() {
        let dir = unique_temp_dir("peek_freshness");
        std::fs::create_dir_all(&dir).expect("create dir");
        let library = sample_library();

        assert!(peek_snapshot_freshness(&dir, "Alice", 1_700_000_005, 10).is_none());

        let snap = LibrarySnapshot {
            version: SNAPSHOT_SCHEMA_VERSION,
            username: "Alice".to_owned(),
            saved_at_unix: 1_700_000_000,
            library,
        };
        let bin_path = binary_snapshot_path(&dir, "Alice");

        for mode in [SnapshotMode::Raw, SnapshotMode::Lz4] {
            let bytes = encode_binary_snapshot(&snap, mode).expect("encode");
            std::fs::write(&bin_path, bytes).expect("write");

            assert_eq!(
                peek_snapshot_freshness(&dir, "alice", 1_700_000_000, 10),
                Some(true)
            );
            assert_eq!(
                peek_snapshot_freshness(&dir, "alice", 1_700_000_009, 10),
                Some(true)
            );
            assert_eq!(
                peek_snapshot_freshness(&dir, "alice", 1_700_000_010, 10),
                Some(false)
            );
            assert_eq!(
                peek_snapshot_freshness(&dir, "alice", 1_699_999_999, 10),
                Some(false)
            );
            assert_eq!(
                peek_snapshot_freshness(&dir, "bob", 1_700_000_000, 10),
                None
            );
        }

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cover_cache_lru_eviction_dedup_and_failure_tracking() {
        let mut cache = CoverCache::new(2);
        let id1 = media_id(1);
        let id2 = media_id(2);
        let id3 = media_id(3);

        assert!(cache.try_mark_in_flight(id1));
        assert!(cache.is_loading(id1));
        assert!(!cache.try_mark_in_flight(id1));

        cache.mark_failed(id1);
        assert!(!cache.is_loading(id1));
        assert!(cache.is_failed(id1));
        assert!(!cache.try_mark_in_flight(id1));
        cache.clear_failures();
        assert!(!cache.is_failed(id1));
        assert!(cache.try_mark_in_flight(id1));

        cache.insert(id1, dummy_protocol());
        assert!(!cache.is_loading(id1));
        assert!(!cache.try_mark_in_flight(id1));
        cache.insert(id2, dummy_protocol());

        assert!(cache.get_mut(id1).is_some());
        cache.insert(id3, dummy_protocol());

        assert!(cache.contains(id1));
        assert!(!cache.contains(id2));
        assert!(cache.contains(id3));

        assert!(cache.take(id1).is_some());
        assert!(!cache.contains(id1));

        let mut min_cache = CoverCache::new(0);
        min_cache.insert(id1, dummy_protocol());
        min_cache.insert(id2, dummy_protocol());
        assert!(!min_cache.contains(id1));
        assert!(min_cache.contains(id2));

        min_cache.clear();
        assert!(!min_cache.contains(id2));
    }

    #[tokio::test]
    async fn cover_loader_loads_from_disk_and_reencodes_off_thread() {
        let dir = unique_temp_dir("cover_disk");
        std::fs::create_dir_all(&dir).expect("create covers dir");

        let loader = CoverLoader::new(reqwest::Client::new(), dir.clone(), test_picker());
        let id = media_id(77);
        let url = "http://127.0.0.1:9/unused.png";
        let disk_path = loader.cover_path(id, url);
        assert!(
            disk_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| {
                    n.starts_with("77_")
                        && std::path::Path::new(n)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("img"))
                })
        );
        std::fs::write(&disk_path, tiny_png_bytes()).expect("write valid png");

        let (tx, mut rx) = mpsc::unbounded_channel();
        loader.request_cover(id, url.to_owned(), Rect::new(0, 0, 10, 10), tx.clone());

        let loaded = rx.recv().await.expect("receive loaded cover");
        assert_eq!(loaded.media_id, id);
        let proto = loaded.result.expect("disk cover decode succeeded");

        CoverLoader::reencode_cover(id, proto, Rect::new(0, 0, 20, 20), tx.clone());
        let resized = rx.recv().await.expect("receive resized cover");
        assert_eq!(resized.media_id, id);
        let proto2 = resized.result.expect("reencode succeeded");

        CoverLoader::reencode_cover(id, proto2, Rect::default(), tx);
        let zero_area = rx.recv().await.expect("receive zero-area reencode");
        assert!(zero_area.result.is_ok());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn cover_loader_rejects_http_error_and_empty_body_without_writing_cache() {
        let dir = unique_temp_dir("cover_http_err");
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback server");
        let addr = listener.local_addr().expect("local addr");
        let server = std::thread::spawn(move || {
            for response in [
                "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found",
                "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            ] {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut req_buf = [0u8; 512];
                    let _ = stream.read(&mut req_buf);
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
            }
        });

        let loader = CoverLoader::new(reqwest::Client::new(), dir.clone(), test_picker());
        let (tx, mut rx) = mpsc::unbounded_channel();

        let id_404 = media_id(91);
        let url_404 = format!("http://{addr}/404.png");
        loader.request_cover(id_404, url_404.clone(), Rect::new(0, 0, 8, 8), tx.clone());
        let res_404 = rx.recv().await.expect("receive 404 result");
        assert!(res_404.result.is_err());
        assert!(!loader.cover_path(id_404, &url_404).exists());

        let id_empty = media_id(92);
        let url_empty = format!("http://{addr}/empty.png");
        loader.request_cover(id_empty, url_empty.clone(), Rect::new(0, 0, 8, 8), tx);
        let res_empty = rx.recv().await.expect("receive empty body result");
        assert!(res_empty.result.is_err());
        assert!(!loader.cover_path(id_empty, &url_empty).exists());

        let _ = server.join();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn cover_loader_deletes_corrupt_disk_file_and_downloads_fresh_bytes() {
        let dir = unique_temp_dir("cover_corrupt");
        std::fs::create_dir_all(&dir).expect("create covers dir");

        let png = tiny_png_bytes();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback server");
        let addr = listener.local_addr().expect("local addr");
        let png_resp = png.clone();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 512];
                let _ = stream.read(&mut req_buf);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    png_resp.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&png_resp);
                let _ = stream.flush();
            }
        });

        let loader = CoverLoader::new(reqwest::Client::new(), dir.clone(), test_picker());
        let id = media_id(88);
        let url = format!("http://{addr}/cover.png");
        let disk_path = loader.cover_path(id, &url);
        std::fs::write(&disk_path, b"corrupt image payload").expect("write corrupt cache");

        let (tx, mut rx) = mpsc::unbounded_channel();
        loader.request_cover(id, url, Rect::new(0, 0, 12, 12), tx);

        let loaded = rx.recv().await.expect("receive recovered cover");
        assert_eq!(loaded.media_id, id);
        assert!(loaded.result.is_ok());

        let persisted = std::fs::read(&disk_path).expect("read refreshed disk cache");
        assert_eq!(persisted, png);

        let _ = server.join();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn cover_loader_retries_once_after_transport_drop() {
        let dir = unique_temp_dir("cover_drop_retry");
        std::fs::create_dir_all(&dir).expect("create covers dir");

        let png = tiny_png_bytes();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback server");
        let addr = listener.local_addr().expect("local addr");
        let png_resp = png.clone();
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut req_buf = [0u8; 512];
                    let _ = stream.read(&mut req_buf);
                    if attempt == 0 {
                        // Drop first connection to simulate dead pooled socket after wake/Wi-Fi blip.
                        drop(stream);
                    } else {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            png_resp.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&png_resp);
                        let _ = stream.flush();
                    }
                }
            }
        });

        let loader = CoverLoader::new(reqwest::Client::new(), dir.clone(), test_picker());
        let id = media_id(89);
        let url = format!("http://{addr}/cover-retry.png");

        let (tx, mut rx) = mpsc::unbounded_channel();
        loader.request_cover(id, url, Rect::new(0, 0, 12, 12), tx);

        let loaded = rx.recv().await.expect("receive retried cover");
        assert_eq!(loaded.media_id, id);
        assert!(
            loaded.result.is_ok(),
            "expected cover download to recover on retry, got: {:?}",
            loaded.result.err()
        );

        let _ = server.join();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn cover_filename_changes_with_url_and_prune_removes_stale_and_excess_files() {
        let dir = unique_temp_dir("cover_prune");
        std::fs::create_dir_all(&dir).expect("create covers dir");

        let id1 = media_id(10);
        let id2 = media_id(20);
        let id3 = media_id(30);

        let old_url_name = cover_filename(id1, "https://cdn.anilist.co/old.jpg");
        let new_url_name = cover_filename(id1, "https://cdn.anilist.co/new.jpg");
        assert_ne!(old_url_name, new_url_name);

        let keep2 = cover_filename(id2, "https://cdn.anilist.co/2.jpg");
        let keep3 = cover_filename(id3, "https://cdn.anilist.co/3.jpg");

        // Legacy unhashed file, stale URL file, orphan file, non-.img temp file, and 3 active files.
        std::fs::write(dir.join("10.img"), b"legacy").unwrap();
        std::fs::write(dir.join(&old_url_name), b"stale").unwrap();
        std::fs::write(dir.join("999_0000000000000001.img"), b"orphan").unwrap();
        std::fs::write(dir.join(".cover.tmp.123"), b"in-flight-tmp").unwrap();

        std::fs::write(dir.join(&new_url_name), b"a").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join(&keep2), b"b").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join(&keep3), b"c").unwrap();

        let active: HashSet<String> = [new_url_name.clone(), keep2.clone(), keep3.clone()]
            .into_iter()
            .collect();
        prune_cover_cache_with_limit(&dir, &active, 2).await;

        assert!(!dir.join("10.img").exists());
        assert!(!dir.join(&old_url_name).exists());
        assert!(!dir.join("999_0000000000000001.img").exists());
        // Temp file untouched, oldest active file evicted by cap=2, 2 newest kept.
        assert!(dir.join(".cover.tmp.123").exists());
        assert!(!dir.join(&new_url_name).exists());
        assert!(dir.join(&keep2).exists());
        assert!(dir.join(&keep3).exists());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn default_cover_cache_retains_48_entries_and_evicts_lru_on_49th() {
        let mut cache = CoverCache::default();
        for idx in 1..=48u32 {
            cache.insert(media_id(idx), dummy_protocol());
        }
        for idx in 1..=48u32 {
            assert!(cache.contains(media_id(idx)), "expected id {idx} in cache");
        }

        // Touch id 1 so id 2 becomes the least-recently-used entry.
        assert!(cache.get_mut(media_id(1)).is_some());

        cache.insert(media_id(49), dummy_protocol());
        assert!(cache.contains(media_id(1)));
        assert!(!cache.contains(media_id(2)));
        assert!(cache.contains(media_id(49)));
    }

    #[test]
    fn pad_cover_vertical_adds_transparent_subcell_margin_around_image() {
        let src =
            DynamicImage::ImageRgba8(ImageBuffer::from_pixel(20, 100, Rgba([200, 100, 50, 255])));
        let padded = pad_cover_vertical(src).to_rgba8();
        assert_eq!(padded.width(), 20);
        // 100 / 50 = 2 px top + 2 px bottom
        assert_eq!(padded.height(), 104);
        assert_eq!(*padded.get_pixel(0, 0), Rgba([0, 0, 0, 0]));
        assert_eq!(*padded.get_pixel(0, 1), Rgba([0, 0, 0, 0]));
        assert_eq!(*padded.get_pixel(0, 2), Rgba([200, 100, 50, 255]));
        assert_eq!(*padded.get_pixel(0, 101), Rgba([200, 100, 50, 255]));
        assert_eq!(*padded.get_pixel(0, 102), Rgba([0, 0, 0, 0]));
        assert_eq!(*padded.get_pixel(0, 103), Rgba([0, 0, 0, 0]));

        // Non-RGBA8 input also converts and preserves exact pixels.
        let rgb_src =
            DynamicImage::ImageRgb8(ImageBuffer::from_pixel(10, 50, image::Rgb([10, 20, 30])));
        let rgb_padded = pad_cover_vertical(rgb_src).to_rgba8();
        assert_eq!(rgb_padded.width(), 10);
        assert_eq!(rgb_padded.height(), 52);
        assert_eq!(*rgb_padded.get_pixel(5, 0), Rgba([0, 0, 0, 0]));
        assert_eq!(*rgb_padded.get_pixel(5, 1), Rgba([10, 20, 30, 255]));
        assert_eq!(*rgb_padded.get_pixel(5, 50), Rgba([10, 20, 30, 255]));
        assert_eq!(*rgb_padded.get_pixel(5, 51), Rgba([0, 0, 0, 0]));
    }

    #[test]
    fn normalize_cover_aspect_center_crops_wider_and_taller_posters_to_2_by_3() {
        let wide =
            DynamicImage::ImageRgba8(ImageBuffer::from_pixel(460, 650, Rgba([1, 2, 3, 255])));
        let cropped_wide = normalize_cover_aspect(wide);
        assert_eq!(cropped_wide.width(), 433);
        assert_eq!(cropped_wide.height(), 650);

        let tall =
            DynamicImage::ImageRgba8(ImageBuffer::from_pixel(460, 720, Rgba([1, 2, 3, 255])));
        let cropped_tall = normalize_cover_aspect(tall);
        assert_eq!(cropped_tall.width(), 460);
        assert_eq!(cropped_tall.height(), 690);

        let exact =
            DynamicImage::ImageRgba8(ImageBuffer::from_pixel(400, 600, Rgba([1, 2, 3, 255])));
        let unchanged = normalize_cover_aspect(exact);
        assert_eq!((unchanged.width(), unchanged.height()), (400, 600));
    }

    #[test]
    fn cover_cache_stores_and_evicts_accent_with_entry() {
        let mut cache = CoverCache::new(2);
        let id1 = media_id(1);
        let id2 = media_id(2);
        let id3 = media_id(3);

        cache.insert_with_accent(id1, dummy_protocol(), Some([240, 120, 40]));
        cache.insert(id2, dummy_protocol());

        assert_eq!(cache.get_accent(id1), Some([240, 120, 40]));
        assert_eq!(cache.get_accent(id2), None);
        assert_eq!(cache.get_accent(id3), None);

        // Touch id1 so id2 is evicted when id3 arrives; id1's accent remains.
        assert!(cache.get_mut(id1).is_some());
        cache.insert_with_accent(id3, dummy_protocol(), Some([80, 160, 220]));
        assert_eq!(cache.get_accent(id1), Some([240, 120, 40]));
        assert_eq!(cache.get_accent(id2), None);
        assert_eq!(cache.get_accent(id3), Some([80, 160, 220]));
    }

    #[tokio::test]
    async fn media_scoped_snapshots_isolate_anime_and_manga_and_logout_removes_both() {
        let dir = unique_temp_dir("media_snapshots");
        let anime_lib = sample_library();
        let mut manga_lib = sample_library();
        manga_lib.items_for_mut(crate::domain::LibraryStatus::Watching)[0].title =
            "Berserk".to_owned();

        save_library_snapshot_for(dir.clone(), "alice".to_owned(), MediaType::Anime, anime_lib)
            .await
            .expect("save anime");
        save_library_snapshot_for(dir.clone(), "alice".to_owned(), MediaType::Manga, manga_lib)
            .await
            .expect("save manga");

        assert!(binary_snapshot_path_for(&dir, "alice", MediaType::Anime).exists());
        assert!(binary_snapshot_path_for(&dir, "alice", MediaType::Manga).exists());

        let loaded_anime =
            load_library_snapshot_for(&dir, "alice", MediaType::Anime).expect("load anime");
        let loaded_manga =
            load_library_snapshot_for(&dir, "alice", MediaType::Manga).expect("load manga");
        assert_eq!(
            loaded_anime
                .library
                .items_for(crate::domain::LibraryStatus::Watching)[0]
                .title,
            "Frieren: Beyond Journey's End"
        );
        assert_eq!(
            loaded_manga
                .library
                .items_for(crate::domain::LibraryStatus::Watching)[0]
                .title,
            "Berserk"
        );

        remove_library_snapshot(&dir, "alice");
        assert!(!binary_snapshot_path_for(&dir, "alice", MediaType::Anime).exists());
        assert!(!binary_snapshot_path_for(&dir, "alice", MediaType::Manga).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn browse_snapshots_roundtrip_and_reject_mismatched_anime_season() {
        let dir = unique_temp_dir("browse_snapshots");
        let item = crate::domain::CatalogMedia {
            id: media_id(901),
            media_type: MediaType::Anime,
            title: "Cached Hit".to_owned(),
            alt_title: None,
            episodes: Some(12),
            release_status: "RELEASING".to_owned(),
            format: Some("TV".to_owned()),
            season: Some(AnimeSeason::Fall),
            season_year: Some(2026),
            next_airing: None,
            average_score: Some(88),
            popularity: Some(50_000),
            genres: vec!["Action".to_owned()],
            studio: None,
            description_text: "Cached.".to_owned(),
            cover_url: None,
            site_url: None,
        };
        let bundle = BrowseBundle {
            trending: vec![item.clone()],
            this_season: vec![item],
            next_season: vec![],
            popular: vec![],
            top_rated: vec![],
        };

        save_browse_snapshot(
            dir.clone(),
            MediaType::Anime,
            AnimeSeason::Fall,
            2026,
            bundle.clone(),
            BrowsePageInfos::default(),
        )
        .await
        .expect("save browse anime");

        let loaded =
            load_browse_snapshot(&dir, MediaType::Anime, AnimeSeason::Fall, 2026).expect("load");
        assert_eq!(loaded.bundle.trending[0].title, "Cached Hit");
        assert!(load_browse_snapshot(&dir, MediaType::Anime, AnimeSeason::Winter, 2027).is_none());

        let mut manga_item = loaded.bundle.trending[0].clone();
        manga_item.media_type = MediaType::Manga;
        manga_item.title = "Cached Manga".to_owned();
        save_browse_snapshot(
            dir.clone(),
            MediaType::Manga,
            AnimeSeason::Fall,
            2026,
            BrowseBundle {
                trending: vec![manga_item],
                ..BrowseBundle::default()
            },
            BrowsePageInfos::default(),
        )
        .await
        .expect("save browse manga");

        // Manga snapshots ignore season/year mismatch because charts are seasonless.
        let loaded_manga = load_browse_snapshot(&dir, MediaType::Manga, AnimeSeason::Spring, 2025)
            .expect("load manga");
        assert_eq!(loaded_manga.bundle.trending[0].title, "Cached Manga");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fast_resize_rgba8_handles_downscale_upscale_identity_and_alpha() {
        let src = ImageBuffer::from_pixel(460, 690, Rgba([100, 150, 220, 255]));
        let down = fast_resize_rgba8(&src, 180, 270);
        assert_eq!(down.dimensions(), (180, 270));
        assert_eq!(*down.get_pixel(90, 135), Rgba([100, 150, 220, 255]));

        let up = fast_resize_rgba8(&down, 360, 540);
        assert_eq!(up.dimensions(), (360, 540));
        assert_eq!(*up.get_pixel(180, 270), Rgba([100, 150, 220, 255]));

        let same = fast_resize_rgba8(&down, 180, 270);
        assert_eq!(same.dimensions(), (180, 270));

        let empty = fast_resize_rgba8(&src, 0, 100);
        assert_eq!(empty.dimensions(), (0, 100));

        // Premultiplied alpha: resizing a padded image keeps fully transparent border rows
        // transparent and avoids darkening opaque interior pixels.
        let padded = pad_cover_vertical(DynamicImage::ImageRgba8(src)).into_rgba8();
        let resized_padded = fast_resize_rgba8(&padded, 180, 280);
        assert_eq!(resized_padded.get_pixel(90, 0)[3], 0);
        assert_eq!(
            *resized_padded.get_pixel(90, 140),
            Rgba([100, 150, 220, 255])
        );
    }

    #[test]
    fn cover_protocol_size_for_matches_ratatui_scale_and_tracks_resize_state() {
        let picker = Picker::halfblocks();
        let img =
            DynamicImage::ImageRgba8(ImageBuffer::from_pixel(460, 690, Rgba([80, 140, 220, 255])));
        let reference = picker.new_resize_protocol(img.clone());
        let mut fast = CoverProtocol::new(img, picker);

        for (w, h) in [(16, 12), (24, 18), (30, 15), (12, 20)] {
            let max_area = Size::new(w, h);
            assert_eq!(
                fast.size_for(max_area),
                reference.size_for(Resize::Scale(None), max_area),
                "size_for mismatch at {w}x{h}"
            );
        }

        let target = Size::new(24, 18);
        let needed = fast
            .needs_resize(target)
            .expect("unencoded protocol needs resize");
        assert!(fast.protocol().is_none());

        fast.resize_encode(needed);
        assert!(fast.protocol().is_some());
        assert_eq!(fast.protocol().map(Protocol::size), Some(needed));
        assert!(fast.needs_resize(target).is_none());

        // Different area triggers a new resize request.
        let larger = Size::new(36, 28);
        let next = fast
            .needs_resize(larger)
            .expect("larger area should trigger resize");
        assert_ne!(next, needed);
        fast.resize_encode(next);
        assert!(fast.needs_resize(larger).is_none());
    }
}

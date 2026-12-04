//! On-disk library snapshots and bounded async cover-image caching.

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lru::LruCache;
use ratatui::layout::Rect;
use ratatui_image::Resize;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::StatefulProtocol;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{Semaphore, mpsc};

use crate::domain::{LibraryCollection, MediaId};

pub const SNAPSHOT_SCHEMA_VERSION: u32 = 2;

pub(crate) const COVER_RESIZE: Resize = Resize::Scale(Some(image::imageops::FilterType::Triangle));

const DEFAULT_COVER_CACHE_CAPACITY: usize = 34;
const MAX_CONCURRENT_COVER_DOWNLOADS: usize = 4;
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
    #[error("failed to serialize library snapshot JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("background snapshot task failed: {0}")]
    Join(#[from] tokio::task::JoinError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibrarySnapshot {
    pub version: u32,
    pub username: String,
    pub saved_at_unix: u64,
    pub library: LibraryCollection,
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
pub fn snapshot_path(cache_dir: &Path, username: &str) -> PathBuf {
    cache_dir.join(format!("library_{}.json", sanitize_username(username)))
}

/// Returns `None` if the snapshot is missing, unreadable, invalid JSON, has a mismatched
/// schema version, or belongs to a different username. Rebuilds search indexes before returning.
#[must_use]
pub fn load_library_snapshot(cache_dir: &Path, username: &str) -> Option<LibrarySnapshot> {
    let path = snapshot_path(cache_dir, username);
    let bytes = std::fs::read(path).ok()?;
    let mut snap: LibrarySnapshot = serde_json::from_slice(&bytes).ok()?;
    if snap.version != SNAPSHOT_SCHEMA_VERSION
        || !snap.username.eq_ignore_ascii_case(username.trim())
    {
        return None;
    }
    snap.library.rebuild_search_indexes();
    Some(snap)
}

pub async fn save_library_snapshot(
    cache_dir: PathBuf,
    username: String,
    library: LibraryCollection,
) -> Result<(), CacheError> {
    tokio::fs::create_dir_all(&cache_dir)
        .await
        .map_err(|source| CacheError::Io {
            path: cache_dir.clone(),
            source,
        })?;

    let dest = snapshot_path(&cache_dir, &username);
    let saved_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let snapshot = LibrarySnapshot {
        version: SNAPSHOT_SCHEMA_VERSION,
        username: username.trim().to_owned(),
        saved_at_unix,
        library,
    };

    let bytes = tokio::task::spawn_blocking(move || serde_json::to_vec(&snapshot)).await??;
    write_file_atomic(&cache_dir, &dest, "library", &bytes).await
}

pub fn remove_library_snapshot(cache_dir: &Path, username: &str) {
    let path = snapshot_path(cache_dir, username);
    let _ = std::fs::remove_file(path);
}

pub struct CoverLoaded {
    pub media_id: MediaId,
    pub result: Result<StatefulProtocol, String>,
}

pub struct CoverCache {
    entries: LruCache<MediaId, StatefulProtocol>,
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

    pub fn get_mut(&mut self, id: MediaId) -> Option<&mut StatefulProtocol> {
        self.entries.get_mut(&id)
    }

    pub fn take(&mut self, id: MediaId) -> Option<StatefulProtocol> {
        self.entries.pop(&id)
    }

    pub fn insert(&mut self, id: MediaId, proto: StatefulProtocol) {
        self.in_flight.remove(&id);
        self.failed.remove(&id);
        self.entries.put(id, proto);
    }

    pub fn try_mark_in_flight(&mut self, id: MediaId) -> bool {
        if self.entries.contains(&id)
            || self.in_flight.contains(&id)
            || self.failed.contains(&id)
        {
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
}

#[derive(Clone)]
pub struct CoverLoader {
    http: reqwest::Client,
    covers_dir: PathBuf,
    picker: Picker,
    semaphore: Arc<Semaphore>,
    decode_semaphore: Arc<Semaphore>,
}

impl CoverLoader {
    #[must_use]
    pub fn new(http: reqwest::Client, covers_dir: PathBuf, picker: Picker) -> Self {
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
        let http = self.http.clone();
        let covers_dir = self.covers_dir.clone();
        let disk_path = self.cover_path(media_id, &url);
        let picker = self.picker;
        let semaphore = Arc::clone(&self.semaphore);
        let decode_semaphore = Arc::clone(&self.decode_semaphore);

        tokio::spawn(async move {
            let result = load_or_fetch_cover(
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
            let _ = tx.send(CoverLoaded { media_id, result });
        });
    }

    pub fn reencode_cover(
        media_id: MediaId,
        mut proto: StatefulProtocol,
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

            let _ = tx.send(CoverLoaded { media_id, result });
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
        if !name.ends_with(".img") {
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

#[allow(
    clippy::too_many_arguments,
    reason = "internal helper coordinates HTTP, disk cache, and bounded decode semaphores"
)]
async fn load_or_fetch_cover(
    http: reqwest::Client,
    covers_dir: PathBuf,
    disk_path: PathBuf,
    picker: Picker,
    semaphore: Arc<Semaphore>,
    decode_semaphore: Arc<Semaphore>,
    url: String,
    target_area: Rect,
) -> Result<StatefulProtocol, String> {
    {
        let decode_permit = Arc::clone(&decode_semaphore)
            .acquire_owned()
            .await
            .map_err(|e| format!("cover decode semaphore closed: {e}"))?;
        if let Ok(disk_bytes) = tokio::fs::read(&disk_path).await {
            if !disk_bytes.is_empty() {
                match decode_and_encode(disk_bytes, picker, target_area).await {
                    Ok(proto) => return Ok(proto),
                    Err(_) => {
                        // Corrupt cached image: delete it and fall back to one fresh download.
                        let _ = tokio::fs::remove_file(&disk_path).await;
                    }
                }
            }
        }
        drop(decode_permit);
    }

    let permit = semaphore
        .acquire_owned()
        .await
        .map_err(|e| format!("cover semaphore closed: {e}"))?;

    let response = http
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("cover download failed: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("cover download returned HTTP {status}"));
    }
    let body = response
        .bytes()
        .await
        .map_err(|e| format!("cover response read failed: {e}"))?;
    // Release network concurrency slot before blocking decode or disk I/O.
    drop(permit);

    if body.is_empty() {
        return Err("cover download returned empty body".to_owned());
    }

    let decode_permit = decode_semaphore
        .acquire_owned()
        .await
        .map_err(|e| format!("cover decode semaphore closed: {e}"))?;
    let proto = decode_and_encode(body.clone(), picker, target_area).await?;
    drop(decode_permit);
    let _ = write_file_atomic(&covers_dir, &disk_path, "cover", body.as_ref()).await;
    Ok(proto)
}

async fn decode_and_encode<B>(
    bytes: B,
    picker: Picker,
    target_area: Rect,
) -> Result<StatefulProtocol, String>
where
    B: AsRef<[u8]> + Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let img = image::load_from_memory(bytes.as_ref())
            .map_err(|e| format!("image decode failed: {e}"))?;
        let img = pad_cover_vertical(img);
        let mut proto = picker.new_resize_protocol(img);
        pre_encode_protocol(&mut proto, target_area);
        Ok(proto)
    })
    .await
    .map_err(|e| format!("cover decode task failed: {e}"))?
}

/// Adds subtle transparent vertical padding (~4% top and bottom) to a decoded cover
/// so terminal image protocols show a balanced sub-cell margin without sacrificing full rows.
fn pad_cover_vertical(img: image::DynamicImage) -> image::DynamicImage {
    let (w, h) = (img.width(), img.height());
    let pad_y = h / 25;
    if w == 0 || h == 0 || pad_y == 0 {
        return img;
    }
    let rgba = img.to_rgba8();
    let mut canvas = image::RgbaImage::from_pixel(w, h + pad_y * 2, image::Rgba([0, 0, 0, 0]));
    image::imageops::replace(&mut canvas, &rgba, 0, i64::from(pad_y));
    image::DynamicImage::ImageRgba8(canvas)
}

fn pre_encode_protocol(proto: &mut StatefulProtocol, target_area: Rect) {
    if target_area.width > 0 && target_area.height > 0 {
        if let Some(rect) = proto.needs_resize(&COVER_RESIZE, target_area) {
            let bg = proto.background_color();
            proto.resize_encode(&COVER_RESIZE, bg, rect);
        }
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
        Picker::from_fontsize((8, 16))
    }

    fn dummy_protocol() -> StatefulProtocol {
        let img = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(
            4,
            4,
            Rgba([200, 100, 50, 255]),
        ));
        test_picker().new_resize_protocol(img)
    }

    fn tiny_png_bytes() -> Vec<u8> {
        let img = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(
            8,
            12,
            Rgba([120, 180, 240, 255]),
        ));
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn snapshot_roundtrip_rebuilds_search_haystack_and_remove_cleans_up() {
        let dir = unique_temp_dir("roundtrip");
        let library = sample_library();

        save_library_snapshot(dir.clone(), "Alice".to_owned(), library.clone())
            .await
            .expect("save snapshot");

        let loaded = load_library_snapshot(&dir, "alice").expect("load snapshot");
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

        // Verify backward compatibility with v2 snapshots lacking `next_airing`.
        let path = snapshot_path(&dir, "Alice");
        let raw_json = std::fs::read_to_string(&path).expect("read snapshot json");
        let mut val: serde_json::Value = serde_json::from_str(&raw_json).expect("parse json");
        val["library"]["lists"][0][0]
            .as_object_mut()
            .expect("item object")
            .remove("next_airing");
        std::fs::write(&path, serde_json::to_vec(&val).expect("serialize legacy")).expect("write");
        let legacy_loaded = load_library_snapshot(&dir, "Alice").expect("load legacy v2 snapshot");
        assert_eq!(
            legacy_loaded.library.get(media_id(42)).unwrap().next_airing,
            None
        );

        remove_library_snapshot(&dir, "Alice");
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn snapshot_rejects_schema_version_and_username_mismatch() {
        let dir = unique_temp_dir("mismatch");
        let library = sample_library();

        save_library_snapshot(dir.clone(), "Alice".to_owned(), library)
            .await
            .expect("save snapshot");

        let path = snapshot_path(&dir, "Alice");
        let raw = std::fs::read(&path).expect("read saved snapshot");
        let mut snap: LibrarySnapshot = serde_json::from_slice(&raw).expect("parse snapshot");

        assert!(load_library_snapshot(&dir, "Bob").is_none());
        snap.username = "Charlie".to_owned();
        std::fs::write(&path, serde_json::to_vec(&snap).expect("serialize")).expect("write");
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        snap.username = "Alice".to_owned();
        snap.version = SNAPSHOT_SCHEMA_VERSION + 1;
        std::fs::write(&path, serde_json::to_vec(&snap).expect("serialize")).expect("write");
        assert!(load_library_snapshot(&dir, "Alice").is_none());

        std::fs::write(&path, b"{not valid json").expect("write invalid json");
        assert!(load_library_snapshot(&dir, "Alice").is_none());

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
        assert!(!cache.try_mark_in_flight(id1));
        cache.clear_failures();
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cover_loader_loads_from_disk_and_reencodes_off_thread() {
        let dir = unique_temp_dir("cover_disk");
        std::fs::create_dir_all(&dir).expect("create covers dir");

        let loader = CoverLoader::new(reqwest::Client::new(), dir.clone(), test_picker());
        let id = media_id(77);
        let url = "http://127.0.0.1:9/unused.png";
        let disk_path = loader.cover_path(id, url);
        assert!(disk_path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("77_") && n.ends_with(".img")));
        std::fs::write(&disk_path, tiny_png_bytes()).expect("write valid png");

        let (tx, mut rx) = mpsc::unbounded_channel();
        loader.request_cover(
            id,
            url.to_owned(),
            Rect::new(0, 0, 10, 10),
            tx.clone(),
        );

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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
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
        loader.request_cover(
            id_404,
            url_404.clone(),
            Rect::new(0, 0, 8, 8),
            tx.clone(),
        );
        let res_404 = rx.recv().await.expect("receive 404 result");
        assert!(res_404.result.is_err());
        assert!(!loader.cover_path(id_404, &url_404).exists());

        let id_empty = media_id(92);
        let url_empty = format!("http://{addr}/empty.png");
        loader.request_cover(
            id_empty,
            url_empty.clone(),
            Rect::new(0, 0, 8, 8),
            tx,
        );
        let res_empty = rx.recv().await.expect("receive empty body result");
        assert!(res_empty.result.is_err());
        assert!(!loader.cover_path(id_empty, &url_empty).exists());

        let _ = server.join();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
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
        loader.request_cover(
            id,
            url,
            Rect::new(0, 0, 12, 12),
            tx,
        );

        let loaded = rx.recv().await.expect("receive recovered cover");
        assert_eq!(loaded.media_id, id);
        assert!(loaded.result.is_ok());

        let persisted = std::fs::read(&disk_path).expect("read refreshed disk cache");
        assert_eq!(persisted, png);

        let _ = server.join();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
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
    fn default_cover_cache_retains_34_entries_and_evicts_lru_on_35th() {
        let mut cache = CoverCache::default();
        for idx in 1..=34u32 {
            cache.insert(media_id(idx), dummy_protocol());
        }
        for idx in 1..=34u32 {
            assert!(cache.contains(media_id(idx)), "expected id {idx} in cache");
        }

        // Touch id 1 so id 2 becomes the least-recently-used entry.
        assert!(cache.get_mut(media_id(1)).is_some());

        cache.insert(media_id(35), dummy_protocol());
        assert!(cache.contains(media_id(1)));
        assert!(!cache.contains(media_id(2)));
        assert!(cache.contains(media_id(35)));
    }

    #[test]
    fn pad_cover_vertical_adds_transparent_subcell_margin_around_image() {
        let src = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(
            20,
            100,
            Rgba([200, 100, 50, 255]),
        ));
        let padded = pad_cover_vertical(src).to_rgba8();
        assert_eq!(padded.width(), 20);
        // 100 / 25 = 4 px top + 4 px bottom
        assert_eq!(padded.height(), 108);
        assert_eq!(*padded.get_pixel(0, 0), Rgba([0, 0, 0, 0]));
        assert_eq!(*padded.get_pixel(0, 3), Rgba([0, 0, 0, 0]));
        assert_eq!(*padded.get_pixel(0, 4), Rgba([200, 100, 50, 255]));
        assert_eq!(*padded.get_pixel(0, 103), Rgba([200, 100, 50, 255]));
        assert_eq!(*padded.get_pixel(0, 104), Rgba([0, 0, 0, 0]));
        assert_eq!(*padded.get_pixel(0, 107), Rgba([0, 0, 0, 0]));
    }
}

//! The lazy zip resource provider.
//!
//! A book's images and stylesheets are read from the archive when a page needs
//! them; a byte-bounded LRU keeps the decompressed bytes for the session, with
//! generated markup pinned separately.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Context;

use cre_book::html::normalize_path;

type LazyResourceZipArchive = zip::ZipArchive<std::fs::File>;

pub(crate) fn open_zip_archive(path: PathBuf) -> Option<LazyResourceZipArchive> {
    let file = std::fs::File::open(path).ok()?;
    zip::ZipArchive::new(file).ok()
}

/// How many decompressed resource bytes are kept cached. Images are read
/// during layout to learn their intrinsic size, so without a bound a book's
/// whole image payload would stay resident for the session.
pub(crate) const DEFAULT_RESOURCE_CACHE_BYTES: usize = 4 * 1024 * 1024;

pub(crate) fn resource_cache_bytes() -> usize {
    std::env::var("CRE_RESOURCE_CACHE_KB")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .map(|value| value.saturating_mul(1024))
        .unwrap_or(DEFAULT_RESOURCE_CACHE_BYTES)
}

/// Image header reading and cost estimates live in `cre-book` now; the names
/// stay here for the generator and for `cre-lib`'s chunk budget.
// The shared book layer owns these; the names stay reachable here because the
// generator and cre-lib call them through this crate. (S6 moves the callers.)
pub struct LazyResource {
    pub epub_path: Option<PathBuf>,
    pub(crate) cache: Arc<Mutex<ResourceCache>>,
    /// Resources the engine itself produced: the SVG wrappers generated for
    /// image-only blocks. They have no zip entry to read again, so the LRU
    /// must never evict them: a book with enough images pushes all of them out
    /// of a byte-bounded cache, and the pages that use them then render blank.
    /// Rewritten spine documents are no longer kept here: normalization runs
    /// at the single decode point (see `enable_page_fit`).
    pub(crate) pinned: Arc<Mutex<HashMap<String, Arc<Vec<u8>>>>>,
    /// Decoded-size estimates by resource key. Probing an image inflates a zip
    /// prefix; chunk planning asks for the same picture once per piece that
    /// mentions it, and the answer cannot change for a given archive.
    pub(crate) probe_cache: Arc<Mutex<HashMap<String, Option<usize>>>>,
    pub(crate) zip_archive: Arc<Mutex<Option<LazyResourceZipArchive>>>,
}

/// Small byte-bounded LRU over decompressed resources.
///
/// Access order lives in a per-entry tick instead of an ordered list: the old
/// `touch` scanned a `VecDeque` and cloned the key on every hit, and every
/// image read on a page is a hit. Eviction pays an O(n) scan, but only when the
/// byte budget is exceeded and n is the handful of entries that fit.
#[derive(Default)]
pub(crate) struct ResourceCache {
    entries: HashMap<String, CacheEntry>,
    pub(crate) bytes: usize,
    limit: usize,
    tick: u64,
}

struct CacheEntry {
    value: Arc<Vec<u8>>,
    used: u64,
}

impl ResourceCache {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            ..Self::default()
        }
    }

    pub(crate) fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Size of a cached resource without touching its LRU stamp: estimating a
    /// book must not make probed entries look recently used.
    pub(crate) fn cached_len(&self, key: &str) -> Option<usize> {
        self.entries.get(key).map(|entry| entry.value.len())
    }

    pub(crate) fn get(&mut self, key: &str) -> Option<Arc<Vec<u8>>> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(key)?;
        entry.used = tick;
        Some(entry.value.clone())
    }

    pub(crate) fn insert(&mut self, key: String, value: Arc<Vec<u8>>) {
        self.tick += 1;
        self.bytes += value.len();
        self.entries.insert(
            key,
            CacheEntry {
                value,
                used: self.tick,
            },
        );
        while self.bytes > self.limit {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(removed.value.len());
            }
        }
    }
}

/// A zip archive is one kind of [`cre_book::ResourceProvider`]; the trait is all
/// that cre-lib needs to know about it.
impl cre_book::ResourceProvider for LazyResource {
    fn get(&self, key: &str) -> Option<std::sync::Arc<Vec<u8>>> {
        LazyResource::get(self, key)
    }

    fn header(&self, key: &str, max_bytes: usize) -> Option<Vec<u8>> {
        LazyResource::header(self, key, max_bytes)
    }

    fn estimated_decoded_bytes(&self, key: &str) -> Option<usize> {
        LazyResource::estimated_decoded_bytes(self, key)
    }

    fn cache_stats(&self) -> (usize, usize) {
        LazyResource::cache_stats(self)
    }

    fn pinned_bytes(&self) -> usize {
        LazyResource::pinned_bytes(self)
    }
}

impl LazyResource {
    pub fn new(path: impl AsRef<Path>) -> Self {
        let path = PathBuf::from(path.as_ref());
        let zip_archive = open_zip_archive(path.clone());
        LazyResource {
            epub_path: Some(path),
            cache: Arc::new(Mutex::new(ResourceCache::new(resource_cache_bytes()))),
            pinned: Arc::new(Mutex::new(HashMap::new())),
            probe_cache: Arc::new(Mutex::new(HashMap::new())),
            zip_archive: Arc::new(Mutex::new(zip_archive)),
        }
    }

    /// Opens the archive and reports why when it is not a readable zip.
    ///
    /// Reading the whole file first would put the book in memory just to
    /// validate it, which is exactly the kind of spike a low-memory device
    /// cannot afford; the zip directory is enough.
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = PathBuf::from(path.as_ref());
        let zip_archive = open_zip_archive(path.clone())
            .with_context(|| format!("open epub zip {}", path.display()))?;
        Ok(LazyResource {
            epub_path: Some(path),
            cache: Arc::new(Mutex::new(ResourceCache::new(resource_cache_bytes()))),
            pinned: Arc::new(Mutex::new(HashMap::new())),
            probe_cache: Arc::new(Mutex::new(HashMap::new())),
            zip_archive: Arc::new(Mutex::new(Some(zip_archive))),
        })
    }

    /// Uncompressed size of a resource without reading it.
    ///
    /// The zip directory has the size of every entry, and resources the engine
    /// generated are already in memory, so the open-time estimate can add up
    /// how much XHTML the spine holds without decompressing the book.
    pub fn uncompressed_size(&self, key: &str) -> Option<u64> {
        let key = normalize_path(key);
        if let Ok(pinned) = self.pinned.lock()
            && let Some(value) = pinned.get(&key)
        {
            return Some(value.len() as u64);
        }
        if let Ok(cache) = self.cache.lock()
            && let Some(len) = cache.cached_len(&key)
        {
            return Some(len as u64);
        }
        let mut maybe_archive = self.zip_archive.lock().ok()?;
        let archive = maybe_archive.as_mut()?;
        let index = entry_index(archive, &key)?;
        let entry = archive.by_index_raw(index).ok()?;
        if entry.is_dir() {
            return None;
        }
        Some(entry.size())
    }

    /// Whether a resource exists, without reading (or decompressing) it.
    pub fn contains(&self, key: &str) -> bool {
        self.uncompressed_size(key).is_some()
    }

    /// Names of every file entry in the archive (directories excluded).
    ///
    /// Used by zip-wrapped formats that are not an EPUB (`.txt.zip`,
    /// `.html.zip`, `.fb2.zip`, ...) to find their main document entry without
    /// decompressing any resource.
    pub fn entry_names(&self) -> Vec<String> {
        let Ok(mut maybe_archive) = self.zip_archive.lock() else {
            return Vec::new();
        };
        let Some(archive) = maybe_archive.as_mut() else {
            return Vec::new();
        };
        let mut names = Vec::with_capacity(archive.len());
        for index in 0..archive.len() {
            if let Ok(entry) = archive.by_index_raw(index)
                && !entry.is_dir()
            {
                names.push(entry.name().to_string());
            }
        }
        names
    }

    pub fn from_map(resources: HashMap<String, Vec<u8>>) -> Self {
        let mut cache = ResourceCache::new(resource_cache_bytes());
        for (key, value) in resources.into_iter() {
            cache.insert(normalize_path(&key), Arc::new(value));
        }
        LazyResource {
            epub_path: None,
            cache: Arc::new(Mutex::new(cache)),
            pinned: Arc::new(Mutex::new(HashMap::new())),
            probe_cache: Arc::new(Mutex::new(HashMap::new())),
            zip_archive: Arc::new(Mutex::new(None)),
        }
    }

    /// Uncompressed size of a resource, straight from the zip directory.
    /// Used to estimate how much a chunk's images will cost when decoded,
    /// without reading (let alone decoding) them.
    pub fn entry_size(&self, key: &str) -> Option<usize> {
        let key = normalize_path(key);
        if let Ok(pinned) = self.pinned.lock()
            && let Some(hit) = pinned.get(&key)
        {
            return Some(hit.len());
        }
        if let Ok(cache) = self.cache.lock()
            && let Some(len) = cache.cached_len(&key)
        {
            return Some(len);
        }
        let mut maybe_archive = self.zip_archive.lock().ok()?;
        let archive = maybe_archive.as_mut()?;
        let index = entry_index(archive, &key)?;
        let entry = archive.by_index(index).ok()?;
        Some(entry.size() as usize)
    }

    /// Estimated decoded (RGBA) size of an image, from its header when the
    /// bytes are available, else from the file size and format.
    ///
    /// The header is read as a prefix (see [`Self::header`]): the chunk budget
    /// asks this for every image a chunk holds, and decompressing each one to
    /// answer it is what made an illustrated book expensive to open.
    pub fn estimated_decoded_bytes(&self, key: &str) -> Option<usize> {
        let key = normalize_path(key);
        {
            let cache = self.probe_cache.lock().unwrap();
            if let Some(cached) = cache.get(&key) {
                return *cached;
            }
        }
        let estimate = cre_book::images::probe_image(self, &key)
            .and_then(|probe| probe.size)
            .map(|(width, height)| (width as usize * height as usize * 4).max(64 * 1024))
            .or_else(|| {
                self.entry_size(&key)
                    .map(|size| cre_book::estimated_decoded_from_size(&key, size))
            });
        self.probe_cache.lock().unwrap().insert(key, estimate);
        estimate
    }

    /// (entries, bytes) currently cached, for tests and diagnostics.
    pub fn cache_stats(&self) -> (usize, usize) {
        let cache = self.cache.lock().unwrap();
        (cache.entry_count(), cache.bytes)
    }

    pub fn get(&self, key: &str) -> Option<Arc<Vec<u8>>> {
        let key = normalize_path(key);
        if let Ok(pinned) = self.pinned.lock()
            && let Some(hit) = pinned.get(&key)
        {
            return Some(hit.clone());
        }
        if let Some(hit) = self.cache.lock().unwrap().get(&key) {
            return Some(hit);
        }
        let bytes = self.read_zip_entry(&key)?;
        let shared = Arc::new(bytes);
        self.cache.lock().unwrap().insert(key, shared.clone());
        Some(shared)
    }

    /// Stores a resource the engine produced. Unlike zip entries, it cannot be
    /// read back from the archive, so it is pinned for the session instead of
    /// going through the LRU.
    pub fn put(&self, key: &str, value: Arc<Vec<u8>>) {
        self.pinned
            .lock()
            .unwrap()
            .insert(normalize_path(key), value);
    }

    /// Bytes held by pinned engine-generated resources (diagnostics).
    pub fn pinned_bytes(&self) -> usize {
        self.pinned
            .lock()
            .map(|pinned| pinned.values().map(|value| value.len()).sum())
            .unwrap_or(0)
    }

    pub(crate) fn read_zip_entry(&self, key: &str) -> Option<Vec<u8>> {
        let mut maybe_archive = self.zip_archive.lock().unwrap();
        let archive = maybe_archive.as_mut()?;
        let index = entry_index(archive, key)?;
        let mut entry = archive.by_index(index).ok()?;
        if entry.is_dir() {
            return None;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        if std::io::copy(&mut entry, &mut bytes).is_err() {
            return None;
        }
        Some(bytes)
    }

    /// The first `max_bytes` of a resource, inflating no further.
    ///
    /// A zip entry is a single deflate stream, so it can be read from its start
    /// but not seeked into; the point is that it can be abandoned early. An
    /// image header lives in the first few kilobytes, so probing a picture's
    /// size costs that instead of the whole entry. Bytes already cached (or an
    /// engine-generated resource) are truncated instead of read again, and the
    /// prefix never enters the LRU: it is not what the layout or the painter
    /// will use.
    pub fn header(&self, key: &str, max_bytes: usize) -> Option<Vec<u8>> {
        let key = normalize_path(key);
        if let Ok(pinned) = self.pinned.lock()
            && let Some(hit) = pinned.get(&key)
        {
            let end = hit.len().min(max_bytes);
            return Some(hit[..end].to_vec());
        }
        if let Ok(mut cache) = self.cache.lock()
            && let Some(value) = cache.get(&key)
        {
            let end = value.len().min(max_bytes);
            return Some(value[..end].to_vec());
        }
        self.read_zip_prefix(&key, max_bytes)
    }

    pub(crate) fn read_zip_prefix(&self, key: &str, max_bytes: usize) -> Option<Vec<u8>> {
        let mut maybe_archive = self.zip_archive.lock().unwrap();
        let archive = maybe_archive.as_mut()?;
        let index = entry_index(archive, key)?;
        let mut entry = archive.by_index(index).ok()?;
        if entry.is_dir() {
            return None;
        }
        let mut bytes = Vec::with_capacity((entry.size() as usize).min(max_bytes));
        let mut limited = std::io::Read::take(&mut entry, max_bytes as u64);
        if std::io::copy(&mut limited, &mut bytes).is_err() {
            return None;
        }
        Some(bytes)
    }
}

/// Index of a resource in the archive, tolerating a differently normalised name.
///
/// `by_name` needs an exact match; a package may list a path with different
/// percent-encoding or a leading `./`, so fall back to a normalised scan.
pub(crate) fn entry_index(archive: &mut LazyResourceZipArchive, key: &str) -> Option<usize> {
    if let Some(index) = archive.index_for_name(key) {
        return Some(index);
    }
    for index in 0..archive.len() {
        if let Some(name) = archive.name_for_index(index)
            && normalize_path(name) == key
        {
            return Some(index);
        }
    }
    None
}

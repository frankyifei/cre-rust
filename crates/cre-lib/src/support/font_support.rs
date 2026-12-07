//! Font file discovery, shared blobs and the Parley font context.
//!
//! `Document` keeps the resulting blobs so a face change can rebuild the
//! context without re-reading the files; these helpers only decide which
//! files to read and how to share their bytes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::{DocumentOptions, support::open};

pub fn resolve_font_paths(options: &DocumentOptions) -> Result<Vec<PathBuf>> {
    let main_path = open::resolve_font_path(options)?;
    let mut paths = vec![main_path];
    for fallback_path in options.fallback_font_paths.iter() {
        if !paths.iter().any(|existing| existing == fallback_path) {
            paths.push(fallback_path.clone());
        }
    }
    Ok(paths)
}

/// Shared font file bytes. Font files can be large (CJK fallbacks are tens of
/// megabytes on Kindles), so they are mmapped when possible: the pages stay
/// file-backed and reclaimable instead of being an anonymous heap copy, and
/// fontique can read outlines lazily. The same allocation is shared between
/// the document's cache and the font collection (no `to_vec()` copies).
pub type FontBlob = Arc<dyn AsRef<[u8]> + Send + Sync>;

pub fn load_font_datas(paths: &[PathBuf]) -> Vec<FontBlob> {
    let mut datas: Vec<FontBlob> = Vec::new();
    for path in paths.iter() {
        if let Some(blob) = load_font_blob(path) {
            datas.push(blob);
        }
    }
    datas
}

/// Loads a font file as a shared, mmapped blob when possible.
pub fn load_font_blob(path: &Path) -> Option<FontBlob> {
    if let Ok(file) = std::fs::File::open(path)
        && let Ok(mapped) = unsafe { memmap2::Mmap::map(&file) }
    {
        return Some(Arc::new(mapped) as FontBlob);
    }
    std::fs::read(path)
        .ok()
        .map(|data| Arc::new(data) as FontBlob)
}

pub(crate) fn collect_font_datas(options: &DocumentOptions) -> Result<Vec<FontBlob>> {
    let paths = resolve_font_paths(options)?;
    if let Some(main_path) = paths.first() {
        let main_font = load_font_blob(main_path)
            .with_context(|| format!("read font {}", main_path.display()))?;
        let mut datas = vec![main_font];
        for fallback_path in paths.iter().skip(1) {
            if let Some(data) = load_font_blob(fallback_path) {
                datas.push(data);
            }
        }
        return Ok(datas);
    }
    Ok(Vec::<FontBlob>::new())
}

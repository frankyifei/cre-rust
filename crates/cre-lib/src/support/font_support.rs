//! Font file discovery, shared blobs and the Parley font context.
//!
//! `Document` keeps the resulting blobs so a face change can rebuild the
//! context without re-reading the files; these helpers only decide which
//! files to read and how to share their bytes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use parley::FontContext;
use parley::fontique::{Blob, Collection, CollectionOptions, FamilyId, GenericFamily, SourceCache};

use crate::{DocumentOptions, style::normalize_family_name, support::open};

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

pub(crate) fn build_font_ctx_with_fallbacks(
    font_datas: &[FontBlob],
    preferred_family: Option<&str>,
) -> FontContext {
    let mut ctx = FontContext {
        source_cache: SourceCache::new_shared(),
        collection: Collection::new(CollectionOptions {
            // A layout clones the context once per chunk; sharing the inner
            // collection turns that into an Arc bump instead of copying the
            // registry of every registered face.
            shared: true,
            system_fonts: false,
        }),
    };
    let family_ids: Vec<FamilyId> = font_datas
        .iter()
        .flat_map(|data| {
            let registered = ctx.collection.register_fonts(Blob::new(data.clone()), None);
            registered
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<FamilyId>>()
        })
        .collect();
    // A collection registers several families from one file. Put the family the
    // reader picked first, so the generators' `serif`/`sans-serif` resolve to
    // that face instead of whichever one happened to be registered first.
    let preferred = preferred_family.and_then(|name| {
        let wanted = normalize_family_name(name);
        let names: Vec<String> = ctx.collection.family_names().map(str::to_string).collect();
        names
            .iter()
            .find(|existing| normalize_family_name(existing) == wanted)
            .and_then(|existing| ctx.collection.family_by_name(existing))
            .map(|family| family.id())
    });
    let mut ordered: Vec<FamilyId> = Vec::with_capacity(family_ids.len());
    if let Some(id) = preferred {
        ordered.push(id);
    }
    ordered.extend(
        family_ids
            .iter()
            .copied()
            .filter(|id| Some(*id) != preferred),
    );
    for generic in [
        GenericFamily::SansSerif,
        GenericFamily::Serif,
        GenericFamily::Monospace,
        GenericFamily::SystemUi,
    ] {
        ctx.collection
            .append_generic_families(generic, ordered.iter().copied());
    }
    ctx
}

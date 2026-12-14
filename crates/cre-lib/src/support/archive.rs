//! Zip-wrapped documents (`.txt.zip`, `.fb2.zip`, `.htmlz`, ...).
//!
//! Non-EPUB zips are not OPF books: they hold one main document entry, with
//! pictures and stylesheets beside it. The archive is still read through
//! [`cre_epub::LazyResource`], so an HTMLZ's images and CSS are served lazily
//! like an EPUB's instead of being copied into memory up front.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};

use cre_book::html::normalize_path;
use cre_epub::LazyResource;

/// Which kind of main document a zip wrapper is expected to hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ZipKind {
    Fb2,
    Txt,
    Markdown,
    Html,
}

/// The archive, its main document entry and that entry's bytes.
pub(crate) struct ZipMain {
    pub archive: Arc<LazyResource>,
    /// Normalized archive path of the main entry.
    pub entry: String,
    pub bytes: Vec<u8>,
    /// Title derived from the archive's file name.
    pub title: Option<String>,
}

impl ZipMain {
    /// Directory part of the main entry (`""` at the archive root), suitable
    /// for resolving relative resources.
    pub fn directory(&self) -> &str {
        self.entry
            .rsplit_once('/')
            .map(|(dir, _)| dir)
            .unwrap_or("")
    }
}

fn extension_groups(kind: ZipKind) -> &'static [&'static [&'static str]] {
    match kind {
        ZipKind::Fb2 => &[&["fb2", "xml"]],
        ZipKind::Txt => &[&["txt", "log"]],
        ZipKind::Markdown => &[&["md", "markdown"]],
        ZipKind::Html => &[&["html", "htm", "xhtml"]],
    }
}

fn extension_of(name: &str) -> String {
    name.rsplit('/')
        .next()
        .unwrap_or(name)
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_junk(name: &str) -> bool {
    let trimmed = name.trim_start_matches("./");
    let base = trimmed.rsplit('/').next().unwrap_or(trimmed);
    trimmed.is_empty()
        || trimmed.starts_with("__MACOSX/")
        || base.starts_with('.')
        || trimmed.ends_with('/')
}

fn depth(name: &str) -> usize {
    name.matches('/').count()
}

/// Picks the main document entry for a zip wrapper.
fn pick_main_entry(names: &[String], kind: ZipKind) -> Option<String> {
    let files: Vec<&String> = names.iter().filter(|name| !is_junk(name)).collect();
    // Calibre HTMLZ always names its entry `index.html` at the root; prefer it
    // over other HTML files a converter may have left in the archive.
    if kind == ZipKind::Html
        && let Some(index) = files.iter().find(|name| {
            let lower = name.to_ascii_lowercase();
            lower == "index.html" || lower == "index.htm" || lower == "index.xhtml"
        })
    {
        return Some(normalize_path(index));
    }
    for group in extension_groups(kind) {
        let matching: Vec<&String> = files
            .iter()
            .copied()
            .filter(|name| group.contains(&extension_of(name).as_str()))
            .collect();
        if let Some(best) = matching
            .iter()
            .min_by_key(|name| (depth(name), name.len(), name.to_ascii_lowercase()))
        {
            return Some(normalize_path(best));
        }
    }
    // A zip with one non-directory entry and no matching extension is still
    // unambiguous; anything else is refused instead of guessing.
    if files.len() == 1 {
        return Some(normalize_path(files[0]));
    }
    None
}

pub(crate) fn open_zip_main(path: &Path, kind: ZipKind) -> Result<ZipMain> {
    let archive =
        Arc::new(LazyResource::open(path).with_context(|| format!("open zip {}", path.display()))?);
    let names = archive.entry_names();
    let entry = pick_main_entry(&names, kind).with_context(|| {
        format!(
            "no {} document found in zip {}",
            match kind {
                ZipKind::Fb2 => "FB2",
                ZipKind::Txt => "text",
                ZipKind::Markdown => "Markdown",
                ZipKind::Html => "HTML",
            },
            path.display()
        )
    })?;
    let bytes = archive
        .get(&entry)
        .with_context(|| format!("read entry {entry} from {}", path.display()))?
        .as_ref()
        .clone();
    Ok(ZipMain {
        archive,
        entry,
        bytes,
        title: archive_title(path),
    })
}

/// `book.fb2.zip` -> `book`, `book.htmlz` -> `book`.
fn archive_title(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    let stripped = if lower.ends_with(".zip") {
        &name[..name.len() - 4]
    } else if lower.ends_with(".htmlz") {
        &name[..name.len() - 6]
    } else {
        name
    };
    Path::new(stripped)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn fb2_zip_ignores_readme_and_picks_the_fb2_entry() {
        let entries = names(&["__MACOSX/._book.fb2", "book.fb2", "readme.txt"]);
        assert_eq!(
            pick_main_entry(&entries, ZipKind::Fb2).as_deref(),
            Some("book.fb2")
        );
    }

    #[test]
    fn htmlz_prefers_root_index_html() {
        let entries = names(&["other.html", "index.html", "images/a.png"]);
        assert_eq!(
            pick_main_entry(&entries, ZipKind::Html).as_deref(),
            Some("index.html")
        );
    }

    #[test]
    fn text_zip_takes_the_shallowest_text_entry() {
        let entries = names(&["docs/a.txt", "b.txt", "images/x.jpg"]);
        assert_eq!(
            pick_main_entry(&entries, ZipKind::Txt).as_deref(),
            Some("b.txt")
        );
    }

    #[test]
    fn compound_suffixes_drive_the_title() {
        assert_eq!(
            archive_title(Path::new("/x/book.fb2.zip")).as_deref(),
            Some("book")
        );
        assert_eq!(
            archive_title(Path::new("/x/book.htmlz")).as_deref(),
            Some("book")
        );
        assert_eq!(
            archive_title(Path::new("/x/book.md.zip")).as_deref(),
            Some("book")
        );
    }
}

//! Opening a book: format detection, option validation and font loading.
//!
//! These helpers decide which container format a path holds and how the
//! reader's font settings become shared font blobs. The document module
//! consumes them when it opens a book.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use cre_book::normalize_path;
use cre_epub::EpubBook;

use crate::{DocumentFormat, DocumentOptions};

pub(crate) fn validate_options(options: &DocumentOptions) -> Result<()> {
    if options.width == 0 || options.height == 0 || options.layout_height == 0 {
        bail!("width, height, and layout_height must be positive");
    }
    if !options.font_size.is_finite() || options.font_size <= 0.0 {
        bail!("font_size must be a positive finite number");
    }
    if !options.viewport_scale.is_finite() || options.viewport_scale <= 0.0 {
        bail!("viewport_scale must be a positive finite number");
    }
    Ok(())
}

pub(crate) fn detect_format(path: &Path) -> DocumentFormat {
    // Palm Database files are identified by their header, not their extension:
    // `.azw` holds either a MOBI 6 or a KF8 payload, and DFT files are often
    // renamed. `sniff_pdb_format` only reads the header.
    if let Some(format) = sniff_pdb_format(path) {
        return format;
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "fb2" => DocumentFormat::Fb2,
        "txt" => DocumentFormat::Txt,
        "md" | "markdown" => DocumentFormat::Markdown,
        "html" | "htm" | "xhtml" | "xml" => DocumentFormat::Html,
        "mobi" | "prc" | "azw" | "pdb" => DocumentFormat::Mobi,
        "azw3" => DocumentFormat::Azw3,
        _ => DocumentFormat::Epub,
    }
}

/// Reads just enough of a Palm Database file to tell MOBI 6 from KF8.
///
/// Both are `BOOKMOBI` containers; the MOBI header's version (8) plus a skeleton
/// table (no `0xFFFFFFFF`) means the payload is KF8/AZW3.
fn sniff_pdb_format(path: &Path) -> Option<DocumentFormat> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0u8; 82];
    file.read_exact(&mut header).ok()?;
    if &header[60..68] != b"BOOKMOBI" && &header[60..68] != b"TEXTREAd" {
        return None;
    }
    if &header[60..68] == b"TEXTREAd" {
        return Some(DocumentFormat::Mobi);
    }
    let record0 = u32::from_be_bytes([header[78], header[79], header[80], header[81]]) as u64;
    file.seek(SeekFrom::Start(record0)).ok()?;
    let mut mobi = [0u8; 0x110];
    let read = file.read(&mut mobi).ok()?;
    let mobi = &mobi[..read];
    if mobi.len() < 0x104 {
        return Some(DocumentFormat::Mobi);
    }
    let version = u32::from_be_bytes([mobi[36], mobi[37], mobi[38], mobi[39]]);
    let skeleton = u32::from_be_bytes([mobi[0xFC], mobi[0xFD], mobi[0xFE], mobi[0xFF]]);
    if version == 8 && skeleton != 0xFFFF_FFFF {
        return Some(DocumentFormat::Azw3);
    }
    Some(DocumentFormat::Mobi)
}

pub(crate) fn resolve_font_path(options: &DocumentOptions) -> Result<PathBuf> {
    if let Some(path) = options.font_path.as_ref() {
        return Ok(path.clone());
    }
    Ok(PathBuf::from(
        std::env::var("CRE_FONT_PATH")
            .unwrap_or_else(|_| "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf".to_string()),
    ))
}

pub(crate) fn epub_cover_image(book: &EpubBook) -> Option<String> {
    let item = book
        .manifest
        .iter()
        .find(|item| {
            item.properties
                .split_whitespace()
                .any(|property| property == "cover-image")
        })
        .or_else(|| {
            book.manifest.iter().find(|item| {
                item.id.eq_ignore_ascii_case("cover")
                    || item
                        .href
                        .rsplit('/')
                        .next()
                        .is_some_and(|name| name.to_ascii_lowercase().starts_with("cover"))
            })
        })?;
    Some(normalize_path(&item.href))
}

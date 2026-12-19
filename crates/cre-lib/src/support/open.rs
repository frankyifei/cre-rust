//! Opening a book: format detection, option validation and font loading.
//!
//! These helpers decide which container format a path holds and how the
//! reader's font settings become shared font blobs. The document module
//! consumes them when it opens a book.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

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

/// How the bytes of a registered document reach its reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Storage {
    /// The file itself is the document (EPUB opens its own zip internally).
    Direct,
    /// A zip archive whose main entry is the document.
    Zip,
    /// TCR text compression, decoded before the text reader sees it.
    Tcr,
}

/// What a path is and how it is wrapped.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DetectedFormat {
    pub format: DocumentFormat,
    pub storage: Storage,
    /// The registered extension that matched, e.g. `"fb2.zip"`; empty when
    /// the EPUB fallback was used.
    pub extension: &'static str,
}

/// Every file extension KOReader's `CreDocument:register()` hands to crengine,
/// with the document format it maps to and how it is wrapped.
///
/// Detection matches the longest suffix, so compound extensions such as
/// `fb2.zip` are listed explicitly. Formats whose reader is not implemented yet
/// still have a row: opening one reports that format as registered but not
/// implemented, instead of falling through to the EPUB default.
pub(crate) const FORMAT_REGISTRY: &[(&str, DocumentFormat, Storage)] = &[
    // Palm Database family; the file header decides MOBI 6 vs KF8/AZW3.
    ("azw", DocumentFormat::Mobi, Storage::Direct),
    ("mobi", DocumentFormat::Mobi, Storage::Direct),
    ("prc", DocumentFormat::Mobi, Storage::Direct),
    ("pdb", DocumentFormat::Mobi, Storage::Direct),
    ("azw3", DocumentFormat::Azw3, Storage::Direct),
    // Electronic-book formats.
    ("fb2", DocumentFormat::Fb2, Storage::Direct),
    ("fb2.zip", DocumentFormat::Fb2, Storage::Zip),
    ("fb3", DocumentFormat::Fb3, Storage::Direct),
    ("tcr", DocumentFormat::Txt, Storage::Tcr),
    // EPUB / HTML family.
    ("epub", DocumentFormat::Epub, Storage::Direct),
    ("epub3", DocumentFormat::Epub, Storage::Direct),
    ("htm", DocumentFormat::Html, Storage::Direct),
    ("html", DocumentFormat::Html, Storage::Direct),
    ("xhtml", DocumentFormat::Html, Storage::Direct),
    ("htm.zip", DocumentFormat::Html, Storage::Zip),
    ("html.zip", DocumentFormat::Html, Storage::Zip),
    ("htmlz", DocumentFormat::Html, Storage::Zip),
    // Document formats: recognised, not implemented yet.
    ("doc", DocumentFormat::Doc, Storage::Direct),
    ("docx", DocumentFormat::Docx, Storage::Direct),
    ("docm", DocumentFormat::Docx, Storage::Direct),
    ("odt", DocumentFormat::Odt, Storage::Direct),
    ("rtf", DocumentFormat::Rtf, Storage::Direct),
    ("rtf.zip", DocumentFormat::Rtf, Storage::Zip),
    ("chm", DocumentFormat::Chm, Storage::Direct),
    // Plain-text family.
    ("txt", DocumentFormat::Txt, Storage::Direct),
    ("txt.zip", DocumentFormat::Txt, Storage::Zip),
    ("log", DocumentFormat::Txt, Storage::Direct),
    ("log.zip", DocumentFormat::Txt, Storage::Zip),
    ("md", DocumentFormat::Markdown, Storage::Direct),
    ("md.zip", DocumentFormat::Markdown, Storage::Zip),
    ("xml", DocumentFormat::Html, Storage::Direct),
    // Other.
    ("svg", DocumentFormat::Svg, Storage::Direct),
    // Existing aliases outside KOReader's list, kept working.
    ("markdown", DocumentFormat::Markdown, Storage::Direct),
];

/// The longest registered extension suffix of `name`, if any.
fn registered_suffix(name: &str) -> Option<(&'static str, DocumentFormat, Storage)> {
    FORMAT_REGISTRY
        .iter()
        .filter(|(ext, _, _)| {
            name.len() > ext.len() + 1
                && name.as_bytes()[name.len() - ext.len() - 1] == b'.'
                && name.ends_with(ext)
        })
        .max_by_key(|(ext, _, _)| ext.len())
        .copied()
}

pub(crate) fn detect_format(path: &Path) -> DetectedFormat {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let registered = registered_suffix(&name);
    // Palm Database files are identified by their header, not their extension:
    // `.azw` holds either a MOBI 6 or a KF8 payload, and DFT files are often
    // renamed. `sniff_pdb_format` only reads the header.
    if let Some(format) = sniff_pdb_format(path) {
        return DetectedFormat {
            format,
            storage: Storage::Direct,
            extension: registered.map(|(ext, _, _)| ext).unwrap_or("pdb"),
        };
    }
    // crengine runs the TCR decoder on any stream carrying the signature, even
    // when the file is named `.txt`.
    if sniff_tcr(path) {
        return DetectedFormat {
            format: DocumentFormat::Txt,
            storage: Storage::Tcr,
            extension: "tcr",
        };
    }
    if let Some((extension, format, storage)) = registered {
        return DetectedFormat {
            format,
            storage,
            extension,
        };
    }
    DetectedFormat {
        format: DocumentFormat::Epub,
        storage: Storage::Direct,
        extension: "",
    }
}

fn sniff_tcr(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut signature = [0u8; 9];
    file.read_exact(&mut signature).is_ok() && &signature == b"!!8-Bit!!"
}

pub(crate) fn is_stub_format(format: DocumentFormat) -> bool {
    matches!(
        format,
        DocumentFormat::Doc
            | DocumentFormat::Docx
            | DocumentFormat::Odt
            | DocumentFormat::Rtf
            | DocumentFormat::Chm
    )
}

pub(crate) fn format_label(format: DocumentFormat) -> &'static str {
    match format {
        DocumentFormat::Epub => "EPUB",
        DocumentFormat::Fb2 => "FB2",
        DocumentFormat::Txt => "TXT",
        DocumentFormat::Html => "HTML",
        DocumentFormat::Markdown => "Markdown",
        DocumentFormat::Mobi => "MOBI",
        DocumentFormat::Azw3 => "AZW3/KF8",
        DocumentFormat::Svg => "SVG",
        DocumentFormat::Fb3 => "FB3",
        DocumentFormat::Doc => "DOC",
        DocumentFormat::Docx => "DOCX/DOCM",
        DocumentFormat::Odt => "ODT",
        DocumentFormat::Rtf => "RTF",
        DocumentFormat::Chm => "CHM",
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
    if let Some(path) = std::env::var_os("CRE_FONT_PATH") {
        return Ok(PathBuf::from(path));
    }
    let bundled =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fonts/DejaVuSerif.ttf");
    if bundled.exists() {
        return Ok(bundled);
    }
    Ok(PathBuf::from(
        "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
    ))
}

pub(crate) fn epub_cover_image(book: &EpubBook) -> Option<String> {
    book.cover_image_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every extension from KOReader's `CreDocument:register()` list.
    const KOREADER_EXTENSIONS: &[&str] = &[
        "azw", "mobi", "prc", "pdb", "fb2", "fb2.zip", "fb3", "tcr", "epub", "epub3", "htm",
        "html", "xhtml", "htm.zip", "html.zip", "htmlz", "doc", "docx", "docm", "odt", "rtf",
        "rtf.zip", "chm", "txt", "txt.zip", "log", "log.zip", "md", "md.zip", "xml", "svg",
    ];

    #[test]
    fn registry_covers_every_koreader_crengine_extension() {
        for extension in KOREADER_EXTENSIONS {
            assert!(
                FORMAT_REGISTRY.iter().any(|(ext, _, _)| ext == extension),
                "missing registered extension: {extension}"
            );
        }
    }

    #[test]
    fn longest_compound_extension_wins() {
        let lookup = registered_suffix;
        assert_eq!(
            lookup("book.fb2.zip"),
            Some(("fb2.zip", DocumentFormat::Fb2, Storage::Zip))
        );
        assert_eq!(
            lookup("book.txt.zip"),
            Some(("txt.zip", DocumentFormat::Txt, Storage::Zip))
        );
        assert_eq!(
            lookup("book.html.zip"),
            Some(("html.zip", DocumentFormat::Html, Storage::Zip))
        );
        assert_eq!(
            lookup("book.rtf.zip"),
            Some(("rtf.zip", DocumentFormat::Rtf, Storage::Zip))
        );
        assert_eq!(
            lookup("book.epub3"),
            Some(("epub3", DocumentFormat::Epub, Storage::Direct))
        );
        assert_eq!(
            lookup("book.epub"),
            Some(("epub", DocumentFormat::Epub, Storage::Direct))
        );
        assert_eq!(lookup("noextension"), None);
        assert_eq!(lookup("myfb2"), None);
    }

    #[test]
    fn storage_kinds_match_the_reader() {
        let storage = |ext: &str| {
            FORMAT_REGISTRY
                .iter()
                .find(|(candidate, _, _)| *candidate == ext)
                .map(|(_, format, storage)| (*format, *storage))
        };
        assert_eq!(storage("tcr"), Some((DocumentFormat::Txt, Storage::Tcr)));
        assert_eq!(storage("log"), Some((DocumentFormat::Txt, Storage::Direct)));
        assert_eq!(
            storage("log.zip"),
            Some((DocumentFormat::Txt, Storage::Zip))
        );
        assert_eq!(
            storage("md.zip"),
            Some((DocumentFormat::Markdown, Storage::Zip))
        );
        assert_eq!(storage("htmlz"), Some((DocumentFormat::Html, Storage::Zip)));
        assert_eq!(storage("svg"), Some((DocumentFormat::Svg, Storage::Direct)));
        assert!(!is_stub_format(DocumentFormat::Fb3));
        for stub in [
            DocumentFormat::Doc,
            DocumentFormat::Docx,
            DocumentFormat::Odt,
            DocumentFormat::Rtf,
            DocumentFormat::Chm,
        ] {
            assert!(is_stub_format(stub), "{stub:?} should be a stub");
        }
        assert!(!is_stub_format(DocumentFormat::Txt));
    }
}

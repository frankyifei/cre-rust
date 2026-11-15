//! A page break must keep a block's own top padding and border.
//!
//! Line boxes are converted with the block's `padding + border` inset, and the
//! first line's `visual_top` reaches up to the block's border-box top, so a
//! break at that block starts the page at the decoration and the text sits
//! `padding + border` below the page margin. This is engine behaviour that the
//! pure paginator only sees as geometry, so it is tested here.
//!
//! Also pins that a chunk whose only content is a picture is one page with the
//! picture on it (an image-only page), which the block branch of the paginator
//! exists for.

use std::path::{Path, PathBuf};

use cre_lib::{Document, DocumentOptions};

fn options() -> DocumentOptions {
    DocumentOptions {
        width: 600,
        height: 800,
        layout_height: 100_000,
        page_margin: 20.0,
        font_size: 18.0,
        font_path: Some(
            Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf").to_path_buf(),
        ),
        fallback_font_paths: Vec::new(),
        font_family: None,
        stylesheet: None,
        embedded_styles_enabled: true,
        viewport_scale: 1.0,
    }
}

fn require_font() {
    let font = Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf");
    assert!(font.exists(), "missing required test font");
}

fn write_page(name: &str, body: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("cre-pagination-decorations");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, format!("<html><body>{body}</body></html>")).unwrap();
    path
}

/// y of the first page line whose text contains `needle`.
fn line_y(doc: &Document, page: usize, needle: &str) -> f32 {
    doc.page_text_boxes(page)
        .unwrap_or_default()
        .into_iter()
        .find(|text| text.text.contains(needle))
        .unwrap_or_else(|| panic!("{needle} is missing from page {page}"))
        .y
}

/// A filler that fills page 1, then a decorated block with a forced break.
#[test]
fn a_forced_break_keeps_the_blocks_top_padding_and_border() {
    require_font();
    let filler = "filler line<br>".repeat(40);
    let body = format!(
        r##"<p>{filler}</p>
<div style="page-break-before: always; padding-top: 40px; border-top: 4px solid #000000;
            background: #eeeeee">DECORATED-TEXT first line</div>"##
    );
    let path = write_page("forced-decoration.html", &body);
    let doc = Document::with_options(&path, &options()).unwrap();
    assert!(doc.page_count() >= 2, "expected the break to make a page");
    let y = line_y(&doc, 2, "DECORATED-TEXT");
    // Page margin 20, then the block's 40px padding and 4px border.
    assert!(
        y >= 20.0 + 40.0,
        "the page break trimmed the decoration: first line y={y} (page margin 20, padding 40, border 4)"
    );
    // ... and the page did not keep the whole filler on it.
    assert!(
        doc.page_text(1).unwrap().contains("filler line"),
        "page 1 should hold the filler"
    );
}

/// The same block, but moved to page 2 by the natural height break instead of
/// an explicit one.
#[test]
fn a_natural_break_keeps_the_blocks_top_padding() {
    require_font();
    let filler = "filler line<br>".repeat(40);
    let body = format!(
        r##"<p>{filler}</p>
<div style="padding-top: 40px; background: #eeeeee">NATURAL-TEXT first line</div>"##
    );
    let path = write_page("natural-decoration.html", &body);
    let doc = Document::with_options(&path, &options()).unwrap();
    assert!(
        doc.page_count() >= 2,
        "expected the block to move to page 2"
    );
    let y = line_y(&doc, 2, "NATURAL-TEXT");
    assert!(
        y >= 20.0 + 40.0,
        "the natural break trimmed the padding: first line y={y}"
    );
}

/// A chunk that holds only a picture is one page, and the picture page has ink
/// at the top: no leading blank page, no clipping.
#[test]
fn an_image_only_chunk_is_one_page_with_the_picture() {
    require_font();
    let body = r##"<div><svg width="400" height="500" viewBox="0 0 400 500">
  <rect width="400" height="500" fill="#000000"/>
</svg></div>"##;
    let path = write_page("image-only.html", body);
    let mut doc = Document::with_options(&path, &options()).unwrap();
    assert_eq!(doc.page_count(), 1, "an image-only chunk is one page");
    let bitmap = doc.render_page(1).unwrap();
    let top_ink = bitmap.data[..(bitmap.width * 40) as usize]
        .iter()
        .filter(|value| **value < 128)
        .count();
    assert!(top_ink > 100, "picture is missing at the top: {top_ink}");
    assert_eq!(doc.page_text(1).unwrap().trim(), "");
}

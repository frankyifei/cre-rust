use std::path::{Path, PathBuf};

use cre_lib::{Document, DocumentOptions, GlyphHinting, PageBitmap};

use crate::common;

fn options(font: &Path) -> DocumentOptions {
    DocumentOptions {
        width: 420,
        height: 220,
        layout_height: 10_000,
        page_margin: 0.0,
        font_size: 20.0,
        ..common::text_options(font)
    }
}

fn write_page(name: &str, body: &str) -> PathBuf {
    let dir = common::temp_dir("glyph-hinting");
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!("<html><body><p style=\"font-size:20px\">{body}</p></body></html>"),
    )
    .unwrap();
    path
}

fn page(bitmap: &PageBitmap) -> &[u8] {
    &bitmap.data
}

#[test]
fn hinting_mode_changes_the_page_and_drops_cached_pixels() {
    let font = common::font(common::SANS);
    let page_path = write_page("hinting.html", "Hamburgefonstiv 123");

    let mut doc = Document::with_options(&page_path, &options(&font)).unwrap();
    let default = page(&doc.render_page(1).unwrap()).to_vec();

    doc.set_font_hinting(GlyphHinting::Disabled);
    let disabled = page(&doc.render_page(1).unwrap()).to_vec();
    assert_ne!(
        default, disabled,
        "disabling hinting must change the painted page, not reuse the cached bitmap"
    );

    doc.set_font_hinting(GlyphHinting::Bytecode);
    let bytecode = page(&doc.render_page(1).unwrap()).to_vec();
    assert_ne!(
        disabled, bytecode,
        "native bytecode hinting must paint differently from unhinted glyphs"
    );

    doc.set_font_hinting(GlyphHinting::AutoHint);
    let auto = page(&doc.render_page(1).unwrap()).to_vec();
    assert_ne!(
        bytecode, auto,
        "automatic hinting must paint differently from the bytecode interpreter"
    );

    // Painting the same mode again reuses the unchanged result.
    doc.set_font_hinting(GlyphHinting::AutoHint);
    assert_eq!(auto, page(&doc.render_page(1).unwrap()));
}

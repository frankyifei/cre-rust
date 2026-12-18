// SVG `<text>` must be drawn with the reader's font.
//
// usvg converts text to paths while parsing, using the font database in its
// options. A Kindle has no system fonts, so the only fonts available are the
// reader's; a drawing that names a family nobody ships still has to fall back
// to that font (usvg falls back to `serif`, and we point `serif` at the
// reader's family).

use std::path::{Path, PathBuf};

use cre_lib::{Document, DocumentOptions};

fn reader_font() -> Option<PathBuf> {
    let path = PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf");
    path.exists().then_some(path)
}

fn options(font: &Path) -> DocumentOptions {
    DocumentOptions {
        width: 600,
        height: 800,
        layout_height: 100_000,
        page_margin: 20.0,
        font_size: 18.0,
        font_path: Some(font.to_path_buf()),
        font_family: None,
        fallback_font_paths: Vec::new(),
        stylesheet: None,
        embedded_styles_enabled: true,
        viewport_scale: 1.0,
    }
}

fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    path
}

fn dark_pixels(bitmap: &cre_lib::PageBitmap) -> usize {
    bitmap.data.iter().filter(|value| **value < 128).count()
}

#[test]
fn svg_cover_text_is_drawn_with_the_reader_font() {
    let Some(font) = reader_font() else {
        return;
    };
    let dir = std::env::temp_dir().join("cre-svg-text");
    // The marker rectangle is 10x10; anything above 100 dark pixels is text.
    // The family is deliberately one nobody ships, so the only way to draw it
    // is usvg's `serif` fallback reaching the reader font.
    write(
        &dir,
        "cover.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120" viewBox="0 0 300 120">
  <rect x="0" y="0" width="10" height="10" fill="#000000"/>
  <text x="10" y="80" font-size="40" font-family="No Such Family" fill="#000000">Cover</text>
</svg>"##,
    );
    let page = write(
        &dir,
        "cover.html",
        r##"<html><body><img src="cover.svg"></body></html>"##,
    );
    let mut doc = Document::with_options(&page, &options(&font)).unwrap();
    let bitmap = doc.render_page(1).unwrap();
    let dark = dark_pixels(&bitmap);
    assert!(
        dark > 200,
        "SVG cover text did not render: {dark} dark pixels (marker alone is 100)"
    );
}

#[test]
fn inline_svg_text_is_visible_on_a_page() {
    let Some(font) = reader_font() else {
        return;
    };
    let dir = std::env::temp_dir().join("cre-svg-text");
    // Blitz resolves SVG fonts through the document Fontique context (beta.7),
    // so inline text uses the reader font without our resvg pre-pass.
    let page = write(
        &dir,
        "inline.html",
        r##"<html><body>
<svg width="300" height="120" viewBox="0 0 300 120">
  <rect x="0" y="0" width="10" height="10" fill="#000000"/>
  <text x="10" y="80" font-size="40" fill="#000000">Cover</text>
</svg>
</body></html>"##,
    );
    let mut doc = Document::with_options(&page, &options(&font)).unwrap();
    let bitmap = doc.render_page(1).unwrap();
    let dark = dark_pixels(&bitmap);
    assert!(
        dark > 200,
        "inline SVG text did not render: {dark} dark pixels (marker alone is 100)"
    );
}

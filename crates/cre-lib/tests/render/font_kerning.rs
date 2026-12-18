use std::path::{Path, PathBuf};

use cre_lib::{Document, DocumentOptions, PageBitmap};

fn require_font(font: &Path) {
    assert!(
        font.exists(),
        "missing required test font: {}",
        font.display()
    );
}

fn options(font: &Path, stylesheet: Option<String>) -> DocumentOptions {
    DocumentOptions {
        width: 420,
        height: 220,
        layout_height: 10_000,
        page_margin: 0.0,
        font_size: 20.0,
        font_path: Some(font.to_path_buf()),
        font_family: None,
        fallback_font_paths: Vec::new(),
        stylesheet,
        embedded_styles_enabled: true,
        viewport_scale: 1.0,
    }
}

fn write_page(name: &str, body: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("cre-font-kerning");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!("<html><body><p style=\"font-size:20px\">{body}</p></body></html>"),
    )
    .unwrap();
    path
}

/// Column of the rightmost glyph ink on the page.
fn ink_right(bitmap: &PageBitmap) -> u32 {
    let width = bitmap.width as usize;
    let mut right = 0;
    for y in 0..bitmap.height as usize {
        for x in 0..width {
            if bitmap.data[y * width + x] < 128 {
                right = right.max(x as u32);
            }
        }
    }
    right
}

#[test]
fn disabling_kerning_in_font_features_widens_the_text() {
    let font = Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf");
    require_font(font);
    let page_path = write_page("kerning.html", "AVAVAVAVAV");

    let mut kerned = Document::with_options(&page_path, &options(font, None)).unwrap();
    let kerned_right = ink_right(&kerned.render_page(1).unwrap());

    // The same rule cre-lua emits for font.kerning.mode = 0.
    let stylesheet = Some(
        r#"body, div, p, span, li, td, th, h1, h2, h3, h4, h5, h6 { font-feature-settings: "chws" 1, "kern" 0 !important; }"#
            .to_string(),
    );
    let mut unkerned = Document::with_options(&page_path, &options(font, stylesheet)).unwrap();
    let unkerned_right = ink_right(&unkerned.render_page(1).unwrap());

    assert!(kerned_right > 0, "the text must paint some ink");
    assert!(
        unkerned_right > kerned_right,
        "kern: 0 must remove the AV pair kerning and push the line wider: \
         ink ends at {unkerned_right} vs {kerned_right}"
    );
}

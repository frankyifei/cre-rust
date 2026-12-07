// Regression guard: selection boxes must follow the glyph ink that is
// actually painted, not parley's quantized line box. For fonts whose outlines
// sit below their typographic metrics, the old box started several pixels
// above the visible text (reported as 3px on 3.epub).
//
// This test builds a font whose declared ascent/descent are much smaller than
// its glyph outlines, then compares the reported text box with the dark rows
// on the rendered page.

use std::path::Path;

use cre_lib::{Document, DocumentOptions};

const BASE: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf";

fn options(font: &Path) -> DocumentOptions {
    DocumentOptions {
        width: 320,
        height: 160,
        layout_height: 10_000,
        page_margin: 0.0,
        font_size: 24.0,
        font_path: Some(font.to_path_buf()),
        font_family: None,
        fallback_font_paths: Vec::new(),
        stylesheet: None,
        embedded_styles_enabled: true,
        viewport_scale: 1.0,
    }
}

/// Force `hhea`/`OS/2` descent close to zero while leaving outlines intact.
fn shallow_descent_font(path: &Path) -> Vec<u8> {
    let mut data = std::fs::read(path).expect("read font");
    let tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    for index in 0..tables {
        let at = 12 + index * 16;
        let tag = &data[at..at + 4];
        let offset = u32::from_be_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize;
        if tag == b"hhea" {
            data[offset + 6..offset + 8].copy_from_slice(&1i16.to_be_bytes());
        } else if tag == b"OS/2" {
            data[offset + 10..offset + 12].copy_from_slice(&1i16.to_be_bytes());
            data[offset + 66..offset + 68].copy_from_slice(&1u16.to_be_bytes());
        }
    }
    data
}

#[test]
fn selection_box_top_tracks_glyph_ink() {
    if !Path::new(BASE).exists() {
        eprintln!("skipping: missing test font {BASE}");
        return;
    }
    let dir = std::env::temp_dir().join("cre-ink-selection");
    std::fs::create_dir_all(&dir).unwrap();
    let font = dir.join("shallow-descent.ttf");
    std::fs::write(&font, shallow_descent_font(Path::new(BASE))).unwrap();
    let page = dir.join("ink.html");
    std::fs::write(
        &page,
        "<html><body><p style=\"font-size:24px\">Hg</p></body></html>",
    )
    .unwrap();

    let mut doc = Document::with_options(&page, &options(&font)).unwrap();
    let box_y = doc.page_text_boxes(1).unwrap()[0].y;
    let bitmap = doc.render_page(1).unwrap();
    let width = bitmap.width as usize;
    let first_ink = (0..bitmap.height as usize)
        .find(|y| (0..width).any(|x| bitmap.data[y * width + x] < 128))
        .expect("the glyph must paint some ink");

    assert!(
        (box_y - first_ink as f32).abs() <= 2.0,
        "selection box starts at {box_y:.1} but glyph ink starts at {first_ink}; \
         the box must follow the painted glyphs, not the font metrics"
    );
}

// A book's embedded subset fonts keep only the ideographs their text uses:
// no Latin glyphs, and often not the `漢` the font sample was built around. If
// the only sample hit is `一` (a low horizontal stroke at ~0.45em) the box
// starts a third of an em below the text - `西游记.epub`'s chapter titles and
// poems, set in embedded subset faces, showed exactly that. The reference must
// come from the ideographs the face does contain.
#[test]
fn selection_box_top_tracks_ideograph_ink_in_a_cjk_subset_face() {
    let font = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/fonts/cjk-subset.ttf"
    ));
    if !font.exists() {
        eprintln!("skipping: missing test font {}", font.display());
        return;
    }
    let dir = std::env::temp_dir().join("cre-ink-selection");
    std::fs::create_dir_all(&dir).unwrap();
    let page = dir.join("cjk-subset.html");
    std::fs::write(
        &page,
        "<html><body><p style=\"font-size:24px\">第一回灵根育孕</p></body></html>",
    )
    .unwrap();

    let mut doc = Document::with_options(&page, &options(font)).unwrap();
    let box_y = doc.page_text_boxes(1).unwrap()[0].y;
    let bitmap = doc.render_page(1).unwrap();
    let width = bitmap.width as usize;
    let first_ink = (0..bitmap.height as usize)
        .find(|y| (0..width).any(|x| bitmap.data[y * width + x] < 128))
        .expect("the glyphs must paint some ink");

    assert!(
        (box_y - first_ink as f32).abs() <= 2.0,
        "selection box starts at {box_y:.1} but glyph ink starts at {first_ink}; \
         a CJK-only subset face must be measured by its ideographs, not by its \
         one low sample glyph"
    );
}

//! Scroll viewport geometry: page bands must tile the document y axis across
//! chunk boundaries, and a viewport must render/select through both sides.

use std::path::{Path, PathBuf};

use cre_lib::{Document, DocumentOptions, PagePosition};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/koreader-test-data")
        .join(name)
}

fn options() -> DocumentOptions {
    DocumentOptions {
        width: 600,
        height: 800,
        layout_height: 100_000,
        page_margin: 24.0,
        font_size: 18.0,
        font_path: Some(PathBuf::from(
            "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
        )),
        ..Default::default()
    }
}

fn open_book() -> Document {
    let font = Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf");
    assert!(font.exists(), "missing required test font");
    Document::with_options_exact(fixture("juliet.epub"), &options()).expect("open juliet")
}

fn fragment(xpointer: &str) -> String {
    xpointer
        .split("DocFragment[")
        .nth(1)
        .and_then(|rest| rest.split(']').next())
        .unwrap_or("")
        .to_string()
}

fn first_chunk_boundary(doc: &Document) -> Option<usize> {
    for page in 1..doc.page_count() {
        let left = fragment(&doc.xpointer_from_page(page).ok()?);
        let right = fragment(&doc.xpointer_from_page(page + 1).ok()?);
        if left != right {
            return Some(page);
        }
    }
    None
}

fn word_on_page(doc: &Document, page: usize) -> Option<f32> {
    for y in 0..800 {
        if let Ok(Some(_word)) = doc.word_at(PagePosition {
            page,
            x: 80.0,
            y: y as f32,
        }) {
            return Some(y as f32);
        }
    }
    None
}

fn boundary_with_text(doc: &Document) -> Option<(usize, f32, f32)> {
    for page in 1..doc.page_count() {
        let left = fragment(&doc.xpointer_from_page(page).ok()?);
        let right = fragment(&doc.xpointer_from_page(page + 1).ok()?);
        if left == right {
            continue;
        }
        let (Some(before), Some(after)) = (word_on_page(doc, page), word_on_page(doc, page + 1))
        else {
            continue;
        };
        return Some((page, before, after));
    }
    None
}

fn ink_rows(bitmap: &cre_lib::PageBitmap, from: u32, to: u32) -> usize {
    let mut ink = 0;
    for y in from..to.min(bitmap.height) {
        for x in 0..bitmap.width {
            if bitmap.data[(y * bitmap.width + x) as usize] < 240 {
                ink += 1;
            }
        }
    }
    ink
}

#[test]
fn page_bands_tile_across_every_page() {
    let doc = open_book();
    assert!(doc.page_count() > 100);
    for page in 1..doc.page_count() {
        let start = doc.page_start_y(page);
        let next = doc.page_start_y(page + 1);
        let height = doc.page_render_height(page);
        assert!(
            ((next - start) - height).abs() <= 1,
            "page {page}: band {} vs render height {height}",
            next - start
        );
        assert_eq!(doc.page_band(page), (start, next));
    }
}

#[test]
fn scroll_viewport_maps_above_and_below_the_window() {
    let mut doc = open_book();
    let (boundary, word_before, word_after) =
        boundary_with_text(&doc).expect("a chunk boundary with text on both sides");
    doc.set_view_mode(true);

    let top = doc.page_start_y(boundary + 1) + 40;
    doc.set_scroll_top(top).unwrap();
    assert_eq!(doc.viewport_top(), top);
    assert_eq!(doc.current_page(), boundary + 1);

    // A point above the viewport belongs to the previous page.
    let above = doc.page_position_from_viewport(80.0, -120.0);
    assert_eq!(above.page, boundary);
    assert!(above.y > 0.0);

    // A point on screen belongs to the page at the viewport top.
    let on_screen = doc.page_position_from_viewport(80.0, 200.0);
    assert_eq!(on_screen.page, boundary + 1);

    // The whole window is one viewport, not a page index.
    let start = doc.page_position_from_viewport(
        80.0,
        word_before - (top - doc.page_start_y(boundary)) as f32,
    );
    let end = doc.page_position_from_viewport(
        80.0,
        word_after + (doc.page_start_y(boundary + 1) - top) as f32,
    );
    let selection = doc
        .selection(start, end)
        .expect("selection")
        .expect("cross-chunk selection");
    assert!(!selection.text.trim().is_empty());
    assert_eq!(
        selection.rects.first().map(|box_| box_.page),
        Some(boundary)
    );
    assert_eq!(
        selection.rects.last().map(|box_| box_.page),
        Some(boundary + 1)
    );
}

#[test]
fn scroll_viewport_renders_both_sides_of_a_chunk_boundary() {
    let mut doc = open_book();
    let boundary = first_chunk_boundary(&doc).expect("juliet has several chunks");
    doc.set_view_mode(true);

    // Start just before the chunk seam: the top rows come from the previous
    // chunk, the rest from the next one.
    let top = doc.page_start_y(boundary + 1) - 40;
    doc.set_scroll_top(top).unwrap();
    let (bitmap, _, _) = doc.render_viewport_with_stats().expect("viewport");
    assert_eq!((bitmap.width, bitmap.height), (600, 800));
    assert!(
        ink_rows(&bitmap, 0, 40) > 0,
        "previous chunk side of the seam is blank"
    );
    assert!(
        ink_rows(&bitmap, 40, 800) > 0,
        "next chunk side of the seam is blank"
    );

    // Moving the viewport changes the composite.
    let before = bitmap.data.clone();
    doc.set_scroll_top(top + 200).unwrap();
    let (after, _, _) = doc.render_viewport_with_stats().expect("viewport moved");
    assert_ne!(before, after.data.clone());
}

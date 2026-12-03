//! Regression guard: the first line of every page must stay selectable.
//!
//! Text pages now start at the first line's ink top, which sits below the
//! line's metric top. The per-page snapshot used to test `line.top >=
//! clip_top` for membership, so the first line of every page fell below the
//! ink-based clip and was dropped from the page: no text box, no hit test,
//! nothing to select. Membership is defined by the page's `content_top` now,
//! and the paint clip by `clip_top`.
//!
//! Reported against 3.epub and jk.epub: the first line of every page could not
//! be selected while the rest of the page worked. This test reproduces the
//! engine-side flow: render the page, find the first row of glyph ink (the
//! line a reader taps), and run the hit test / word query there.
//!
//! The document must be one wrapped paragraph: a page that starts on an
//! inter-block line box (a paragraph gap, a `<br>` newline) starts above the
//! first text line and hides the bug, exactly like it does in a real book
//! between chapters but not inside a chapter.

use std::path::{Path, PathBuf};

use cre_lib::{Document, DocumentOptions, PagePosition};

const FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf";

fn options() -> DocumentOptions {
    DocumentOptions {
        width: 360,
        height: 240,
        layout_height: 100_000,
        page_margin: 12.0,
        font_size: 16.0,
        font_path: Some(Path::new(FONT).to_path_buf()),
        fallback_font_paths: Vec::new(),
        font_family: None,
        stylesheet: None,
        embedded_styles_enabled: true,
        viewport_scale: 1.0,
    }
}

fn write_book(lines: usize) -> PathBuf {
    let dir = std::env::temp_dir().join("cre-first-line-selection");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("markers.html");
    let mut body = String::from("<p>");
    for index in 0..lines {
        body.push_str(&format!("MARK-{index:02} "));
        body.push_str("the quick brown fox jumps over the lazy dog again ");
    }
    body.push_str("</p>");
    std::fs::write(&path, format!("<html><body>{body}</body></html>")).unwrap();
    path
}

#[test]
fn every_pages_first_line_is_in_the_page_and_hit_tests() {
    if !Path::new(FONT).exists() {
        eprintln!("skipping: missing test font {FONT}");
        return;
    }
    let path = write_book(40);
    let mut doc = Document::with_options(&path, &options()).unwrap();
    let pages = doc.page_count();
    assert!(pages >= 3, "expected multiple pages, got {pages}");

    // No word may vanish between pages: a dropped first line takes its text
    // with it.
    let mut all = String::new();
    for page in 1..=pages {
        all.push('\n');
        all.push_str(&doc.page_text(page).unwrap());
    }
    for index in 0..40 {
        let marker = format!("MARK-{index:02}");
        let count = all.matches(&marker).count();
        assert_eq!(
            count, 1,
            "{marker} appears {count} times across the page texts"
        );
    }

    for page in 1..=pages {
        let bitmap = doc.render_page(page).unwrap();
        let width = bitmap.width as usize;
        let first_ink_row = (0..bitmap.height as usize)
            .find(|y| (0..width).any(|x| bitmap.data[y * width + x] < 128))
            .unwrap_or_else(|| panic!("page {page} paints no ink"));
        let ink_x = (0..width)
            .find(|x| bitmap.data[first_ink_row * width + x] < 128)
            .expect("the first ink row has an inked pixel");

        // The topmost text box must cover the first painted ink: that is what
        // makes the line tappable.
        let boxes = doc.page_text_boxes(page).unwrap();
        let first = boxes
            .iter()
            .min_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap_or_else(|| panic!("page {page} has no text boxes"));
        assert!(
            (first.y - first_ink_row as f32).abs() <= 2.0,
            "page {page}: first text box starts at {:.1} but the first ink row is {first_ink_row} \
             (box text {:?})",
            first.y,
            first.text
        );

        // A tap on the first line's ink must find text, and a word.
        let position = PagePosition {
            page,
            x: ink_x as f32 + 0.5,
            y: first_ink_row as f32 + 1.0,
        };
        let hit = doc
            .hit_test(position)
            .unwrap()
            .unwrap_or_else(|| panic!("no hit test on page {page}'s first line at {position:?}"));
        assert!(
            !hit.text.is_empty(),
            "page {page} first-line hit has no text"
        );
        assert!(
            doc.word_at(position).unwrap().is_some(),
            "no word under page {page}'s first line at {position:?}"
        );
    }
}

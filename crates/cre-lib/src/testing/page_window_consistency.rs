//! Cross-consumer page-window consistency guard (T1).
//!
//! A page window is consumed in several places: the layout's line→page table,
//! `snapshot_page_boxes`, `crate::reading::xpointer::line_for_page`, `page_containing_top` and
//! the geometric XPointer fallback. Each has its own copy of the membership
//! rule, so a change to one can silently leave another behind - the regression
//! that put `page_for_text_node` on the ink clip (see `1929768`) was exactly
//! that. These tests walk every page of a laid-out document and require all
//! consumers to name the same lines, on the same page.
//!
//! This lives in the crate (not `tests/`) because the consumers that have to
//! agree are crate-private; an integration test cannot call them.
//!
//! The documents are a generated single-paragraph book (page starts inside a
//! paragraph, which is where anchor mistakes show), the `juliet.epub` fixture,
//! and any EPUBs named in `CRE_CONSISTENCY_EPUB` (colon-separated) for local
//! runs against real books.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::*;

const FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf";

/// A glyph fallback for CJK books, so their pages actually paint (a Latin-only
/// font leaves the text blank and the render check meaningless).
const CJK_FALLBACKS: &[&str] = &[
    "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    "/usr/share/fonts/truetype/cjk/NotoSansSC-VF.ttf",
];

fn options(font_size: f32) -> DocumentOptions {
    DocumentOptions {
        width: 600,
        height: 800,
        layout_height: 100_000,
        page_margin: 24.0,
        font_size,
        font_path: Some(Path::new(FONT).to_path_buf()),
        fallback_font_paths: CJK_FALLBACKS
            .iter()
            .map(PathBuf::from)
            .filter(|path| path.exists())
            .collect(),
        font_family: None,
        stylesheet: None,
        embedded_styles_enabled: true,
        viewport_scale: 1.0,
    }
}

fn font_available() -> bool {
    if Path::new(FONT).exists() {
        true
    } else {
        eprintln!("skipping: missing test font {FONT}");
        false
    }
}

/// A book of one long paragraph: consecutive pages start inside a block (not
/// at a block boundary), which is the shape that broke the XPointer fallback.
fn marker_book(dir_name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(dir_name);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("markers.html");
    let mut body = String::from("<p>");
    for index in 0..1200 {
        body.push_str(&format!(
            "MARK-{index:03} the quick brown fox jumps over the lazy dog again "
        ));
    }
    body.push_str("</p>");
    std::fs::write(&path, format!("<html><body>{body}</body></html>")).unwrap();
    path
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/koreader-test-data")
        .join(name)
}

/// Every page's consumers must name the same lines, on the same page.
fn check_document(doc: &Document) {
    let pages = doc.page_count();
    assert!(pages >= 1);
    for page in 1..=pages {
        check_page(doc, page);
    }
}

fn check_page(doc: &Document, page: usize) {
    let meta = *doc
        .page_table
        .page_at(page - 1)
        .expect("page is in the page table");
    let chunk = meta.chunk();
    let first_page = doc.page_table.first_page(chunk);
    let line_base = doc.page_table.line_base(chunk);
    let local_page = page - first_page; // 0-based
    let Some(layout) = doc.page_table.layout(chunk) else {
        // A stand-in page of a chunk that has not been laid out; there is no
        // real geometry to compare yet.
        return;
    };

    // (a) The page snapshot's line set equals the layout's line→page mapping.
    let snapshot = doc
        .page_snapshot_boxes(page)
        .unwrap_or_else(|error| panic!("page {page}: snapshot failed: {error}"));
    let snapshot_set: HashSet<usize> = snapshot
        .iter()
        .map(|line| line.global_line - line_base)
        .collect();

    let mapped = doc
        .with_active_chunk(chunk, |active| {
            let mut key_to_lines: HashMap<(NodeKey, usize), Vec<usize>> = HashMap::new();
            for (line_index, line) in active.lines.iter().enumerate() {
                key_to_lines
                    .entry((line.node_id, line.text_start))
                    .or_default()
                    .push(line_index);
            }

            // (a) continuation: the lines the layout assigned to this page,
            // restricted to lines the snapshot would carry (visible text).
            let mut owned = HashSet::new();
            for entry in layout.lines.iter().filter(|entry| entry.page == local_page) {
                if let Some(indices) = key_to_lines.get(&(entry.block, entry.offset as usize)) {
                    owned.extend(indices.iter().copied());
                }
            }
            // The snapshot only carries lines with visible text; compare that
            // side of the check against the same restriction. Line ownership
            // (b, e) uses the full set: a page can own a blank line box.
            let mut mapped = owned.clone();
            mapped.retain(|&line_index| {
                let line = &active.lines[line_index];
                line_text_from_root(&active.doc, line).is_some_and(|text| !text.trim().is_empty())
            });

            // (b) `line_for_page` names a line that is on the page.
            if !snapshot_set.is_empty() {
                let picked = crate::reading::xpointer::line_for_page(&active.lines, &active.page_starts, local_page + 1)
                    .unwrap_or_else(|error| panic!("page {page}: line_for_page failed: {error}"));
                if picked.text_end > picked.text_start {
                    let picked_index = active
                        .lines
                        .iter()
                        .position(|line| std::ptr::eq(line, picked))
                        .expect("the picked line is one of the chunk's lines");
                    assert!(
                        owned.contains(&picked_index),
                        "page {page}: line_for_page names line {picked_index} (top {}), \
                         which the page does not own (owned: {owned:?})",
                        picked.top
                    );
                }
            }

            // (c) The page-start XPointer resolves back to this page through
            // the geometric path that bookmarks and jumps use when the stored
            // page-start map has no entry (a chunk laid out after the jump).
            if let Some(xpointer_text) = doc.page_xpointer(page) {
                let resolved = crate::reading::xpointer::page_from_xpointer(
                    &active.doc,
                    &active.lines,
                    &active.layout_maps,
                    &active.page_starts,
                    &xpointer_text,
                )
                .unwrap_or_else(|error| {
                    panic!("page {page}: page-start XPointer {xpointer_text} failed: {error}")
                });
                let element_form = crate::parse_text_position(&xpointer_text)
                    .map(|position| position.element)
                    .unwrap_or(false);
                if element_form {
                    // Only a page with no line box to anchor to (a blank page)
                    // stores an element position. Such a page starts inside the
                    // epsilon band of the next page's boundary, where the
                    // forward selection and the reverse lookup can disagree by
                    // one page; the stored page-start map is authoritative
                    // there. P2 unifies the predicate (`owns_top`) and this
                    // allowance can tighten then.
                    assert!(
                        resolved.abs_diff(local_page + 1) <= 1,
                        "page {page}: element page-start XPointer {xpointer_text} \
                         resolves to local page {resolved}, more than one page away"
                    );
                } else {
                    assert_eq!(
                        resolved,
                        local_page + 1,
                        "page {page}: page-start XPointer {xpointer_text} resolves to local page {resolved}"
                    );
                }
            }

            // (e) Every line start on the page resolves back to this page.
            for &line_index in &snapshot_set {
                let line = &active.lines[line_index];
                let Ok(position) =
                    crate::reading::xpointer::position_for_line_offset(
                        &active.doc,
                        &active.layout_maps,
                        line,
                        0,
                    )
                else {
                    continue;
                };
                let xpointer_text = position.to_xpointer();
                let resolved = crate::reading::xpointer::page_from_xpointer(
                    &active.doc,
                    &active.lines,
                    &active.layout_maps,
                    &active.page_starts,
                    &xpointer_text,
                )
                .unwrap_or_else(|error| {
                    panic!("page {page}: line-start XPointer {xpointer_text} failed: {error}")
                });
                assert_eq!(
                    resolved,
                    local_page + 1,
                    "page {page}: line {line_index} start (top {}) {xpointer_text} \
                     resolves to local page {resolved}",
                    line.top
                );
            }

            Ok(mapped)
        })
        .unwrap();

    assert_eq!(
        mapped, snapshot_set,
        "page {page}: the layout's line→page mapping and the page snapshot disagree"
    );
}

/// (d) A tap on the first and the last line of the page finds text.
fn check_hit_tests(doc: &mut Document, page: usize) {
    let boxes = doc
        .page_text_boxes(page)
        .unwrap_or_else(|error| panic!("page {page}: text boxes failed: {error}"));
    let Some(first) = boxes.iter().min_by(|a, b| a.y.total_cmp(&b.y)) else {
        return; // a picture page has no text to tap
    };
    let last = boxes
        .iter()
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("at least one box");

    let bitmap = doc
        .render_page(page)
        .unwrap_or_else(|error| panic!("page {page}: render failed: {error}"));
    let width = bitmap.width as usize;
    let height = bitmap.height as usize;

    for box_ in [first, last] {
        let top = box_.y.max(0.0) as usize;
        let bottom = ((box_.y + box_.height).max(0.0) as usize).min(height);
        let left = box_.x.max(0.0) as usize;
        let right = ((box_.x + box_.width).max(0.0) as usize).min(width);
        // Look for ink inside the box itself: a row of the page can hold ink
        // from another line (a neighbouring line's descender), which is not
        // what a tap on this box means to hit.
        let row = (top..bottom)
            .find(|&y| (left..right).any(|x| bitmap.data[y * width + x] < 128))
            .unwrap_or_else(|| {
                panic!(
                    "page {page}: no ink inside the box {:.1}..{:.1} ({:?})",
                    box_.y,
                    box_.y + box_.height,
                    box_.text
                )
            });
        let column = (left..right)
            .find(|&x| bitmap.data[row * width + x] < 128)
            .expect("the row found above has an inked pixel");
        // Truncating the box's fractional edges to pixels can put the tap a
        // fraction outside the box; clamp it back inside.
        let position = PagePosition {
            page,
            x: (column as f32 + 0.5)
                .max(box_.x + 0.5)
                .min(box_.x + box_.width - 0.5),
            y: (row as f32 + 0.5)
                .max(box_.y + 0.5)
                .min(box_.y + box_.height - 0.5),
        };
        let hit = doc
            .hit_test(position)
            .unwrap_or_else(|error| panic!("page {page}: hit test failed: {error}"))
            .unwrap_or_else(|| panic!("page {page}: no hit at the first ink of {:?}", box_.text));
        assert!(!hit.text.is_empty(), "page {page}: empty hit text");
        assert!(
            doc.word_at(position)
                .unwrap_or_else(|error| panic!("page {page}: word_at failed: {error}"))
                .is_some(),
            "page {page}: no word at the first ink of {:?}",
            box_.text
        );
    }
}

#[test]
fn marker_book_consumers_agree_at_14_and_22() {
    if !font_available() {
        return;
    }
    for font_size in [14.0f32, 22.0] {
        let path = marker_book("cre-page-window-markers");
        let mut doc = Document::with_options_exact(&path, &options(font_size)).unwrap();
        assert!(doc.page_count() > 5, "font {font_size}: book too short");
        check_document(&doc);
        for page in 1..=doc.page_count() {
            check_hit_tests(&mut doc, page);
        }
    }
}

#[test]
fn juliet_consumers_agree() {
    if !font_available() || !fixture("juliet.epub").exists() {
        eprintln!("skipping: need DejaVuSerif and juliet.epub");
        return;
    }
    let mut doc = Document::with_options_exact(fixture("juliet.epub"), &options(22.0)).unwrap();
    check_document(&doc);
    for page in 1..=doc.page_count() {
        check_hit_tests(&mut doc, page);
    }
}

/// Real books, for local runs: `CRE_CONSISTENCY_EPUB=/path/a.epub:/path/b.epub`.
/// Rendering (d) is limited to a sample; the structural checks cover every page.
#[test]
fn configured_epubs_consumers_agree() {
    let Some(paths) = std::env::var_os("CRE_CONSISTENCY_EPUB") else {
        return;
    };
    if !font_available() {
        return;
    }
    for path in std::env::split_paths(&paths) {
        if !path.exists() {
            eprintln!("skipping missing book {}", path.display());
            continue;
        }
        let mut doc = Document::with_options_exact(&path, &options(22.0)).unwrap();
        let pages = doc.page_count();
        eprintln!("{}: {pages} pages at font 22", path.display());
        check_document(&doc);
        for page in [1, pages / 4, pages / 2, pages * 3 / 4, pages] {
            check_hit_tests(&mut doc, page);
        }
    }
}

/// T3: golden page counts, recorded on the tree before the page-window
/// refactor. P1/P2 (same numbers out, consumers migrated) must keep them; P3
/// may change them on purpose, and the change then needs to be listed in that
/// commit. Run locally with `CRE_GOLDEN_EPUB=~/ebooks/3.epub`; the book is
/// used from `~/ebooks` when present, so the test skips elsewhere.
#[test]
fn golden_page_counts() {
    let path = std::env::var_os("CRE_GOLDEN_EPUB")
        .map(PathBuf::from)
        .or_else(|| {
            let home = PathBuf::from(std::env::var_os("HOME")?).join("ebooks/3.epub");
            home.exists().then_some(home)
        });
    let Some(path) = path.filter(|path| path.exists()) else {
        return;
    };
    if !font_available() {
        return;
    }
    // (font size, page count at 600x800)
    for (font_size, expected) in [(14.0f32, 234usize), (22.0, 519)] {
        let doc = Document::with_options_exact(&path, &options(font_size)).unwrap();
        eprintln!(
            "{} at font {font_size}: {} pages",
            path.display(),
            doc.page_count()
        );
        assert_eq!(
            doc.page_count(),
            expected,
            "page count changed at font {font_size} ({})",
            path.display()
        );
    }
}

#[test]
fn t4_first_line_local_y_spread() {
    let Some(paths) = std::env::var_os("CRE_T4_EPUB") else {
        return;
    };
    if !font_available() {
        return;
    }
    for path in std::env::split_paths(&paths) {
        if !path.exists() {
            continue;
        }
        let doc = Document::with_options_exact(&path, &options(22.0)).unwrap();
        let mut values: Vec<(usize, f32)> = Vec::new();
        for page in 2..=doc.page_count().min(50) {
            let meta = *doc
                .page_table
                .page_at(page - 1)
                .expect("page is in the page table");
            let window = meta.window();
            let mut value = None;
            doc.with_active_chunk(meta.chunk(), |active| {
                let first = active
                    .lines
                    .iter()
                    .filter(|line| line.text_end > line.text_start && window.owns_top(line.top))
                    .min_by(|a, b| a.top.total_cmp(&b.top));
                if let Some(line) = first
                    && (line.visual_top - window.own_top).abs() < 0.5
                {
                    value = Some(line.top - window.origin);
                }
                Ok(())
            })
            .unwrap();
            if let Some(value) = value {
                values.push((page, value));
            }
        }
        if let Some((min, max)) =
            values
                .iter()
                .map(|(_, value)| *value)
                .fold(None, |acc: Option<(f32, f32)>, v| {
                    Some(match acc {
                        Some((lo, hi)) => (lo.min(v), hi.max(v)),
                        None => (v, v),
                    })
                })
        {
            eprintln!(
                "T4 {}: {} ordinary pages 2..50, local metric top {min:.3}..{max:.3} spread {:.3}",
                path.display(),
                values.len(),
                max - min
            );
            assert!(
                max - min <= 0.5,
                "{}: the first line's baseline moves by {:.3}px between pages; \
             the page origin must not depend on the line's glyphs",
                path.display(),
                max - min
            );
        }
    }
}

/// T5: a line's selection box follows that line's own ink, in any script, and
/// adjacent boxes meet exactly.
///
/// The box top is the highest glyph outline the line paints, so a line of only
/// x-height letters starts lower than a line of capitals - the difference is
/// the text's, not a font sample's. Within a paragraph each box ends where the
/// next line's ink begins, so a highlighted paragraph has no gaps or overlaps
/// (and a tap between two lines still belongs to exactly one of them).
#[test]
fn selection_boxes_follow_the_line_ink() {
    if !font_available() {
        return;
    }
    let dir = std::env::temp_dir().join("cre-selection-line-ink");
    std::fs::create_dir_all(&dir).unwrap();
    let open = |name: &str, body: &str| {
        let path = dir.join(name);
        std::fs::write(&path, format!("<html><body><p>{body}</p></body></html>")).unwrap();
        Document::with_options_exact(&path, &options(22.0)).unwrap()
    };
    let x_doc = open("x.html", &"x ".repeat(600));
    let h_doc = open("h.html", &"H ".repeat(600));

    let x_boxes = x_doc.page_text_boxes(1).unwrap();
    let h_boxes = h_doc.page_text_boxes(1).unwrap();
    assert!(x_boxes.len() >= 3 && h_boxes.len() >= 3);
    // The x-height line's ink (and so its box) starts several pixels below a
    // capital line's; measuring the font instead made the two equal.
    assert!(
        x_boxes[0].y > h_boxes[0].y + 1.0,
        "an x-height line's box starts at {:.3}, a capital line's at {:.3}; \
         the box must follow the line's own ink",
        x_boxes[0].y,
        h_boxes[0].y
    );

    for boxes in [&x_boxes, &h_boxes] {
        for pair in boxes.windows(2) {
            let gap = pair[1].y - (pair[0].y + pair[0].height);
            assert!(
                gap.abs() <= 1.0,
                "adjacent selection boxes must meet within 1px, gap {gap:.3}: {:?} -> {:?}",
                pair[0],
                pair[1]
            );
        }
    }
}

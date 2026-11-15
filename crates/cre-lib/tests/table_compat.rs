//! The table compatibility rewrites: declared cell sizes are floors, and a
//! `<caption>` must survive.
//!
//! Both were written for Blitz 0.3.0-beta.4: it treated `td { width }`/`height`
//! as the row's exact size (cells collapsed, rows painted over each other) and
//! its table layout dropped `<caption>` entirely.
//!
//! The equivalence test below is the guard: for the same document, CSS that
//! declares `width`/`height` on a cell must lay out exactly like the same CSS
//! written as `min-width`/`min-height` (what a browser does). It fails while
//! upstream treats the declaration as exact and the rewrite is missing, and it
//! still passes (without the rewrite) once upstream treats it as a floor - that
//! is the signal to delete the rewrite.
use std::path::{Path, PathBuf};

use cre_lib::{Document, DocumentOptions};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn options() -> DocumentOptions {
    DocumentOptions {
        width: 600,
        height: 800,
        layout_height: 100_000,
        page_margin: 32.0,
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

fn page_one(path: &Path) -> cre_lib::PageBitmap {
    let mut doc = Document::with_options(path, &options()).unwrap();
    doc.render_page(1).unwrap()
}

#[test]
fn a_declared_cell_size_lays_out_like_a_floor() {
    require_font();
    let dir = std::env::temp_dir().join("cre-table-floor");
    std::fs::create_dir_all(&dir).unwrap();
    let body = r##"<table>
<caption>CAPTION-TEXT</caption>
<tr><td>ROW1-TEXT one two three four five six seven eight nine ten eleven twelve</td><td>ROW1-SIDE</td></tr>
<tr><td>ROW2-TEXT one two three four five six seven eight nine ten eleven</td><td>ROW2-SIDE</td></tr>
</table>
<p>AFTER-TABLE</p>"##;
    let page = |name: &str, rule: &str| {
        let html = format!(
            "<html><head><style>table {{ border-collapse: collapse; width: 100%; }} \
             td {{ {rule}; border: 1px solid #000; padding: 2px; vertical-align: top; }} \
             </style></head><body>{body}</body></html>"
        );
        let path = dir.join(name);
        std::fs::write(&path, html).unwrap();
        page_one(&path)
    };
    // The first file says what books say; the second says what a browser means.
    let declared = page("declared.html", "width: 1em; height: 1em");
    let floors = page("floors.html", "min-width: 1em; min-height: 1em");
    assert_eq!(
        declared.data, floors.data,
        "a cell's declared width/height must be a floor: the layout with \
         `width/height` differs from `min-width/min-height` (size {}x{})",
        declared.width, declared.height
    );
}

#[test]
fn table_rows_grow_and_the_caption_survives() {
    require_font();
    let doc = Document::with_options(fixture("table-compat.html"), &options()).unwrap();
    let boxes = doc.page_text_boxes(1).unwrap();
    let find = |needle: &str| {
        boxes
            .iter()
            .find(|text| text.text.contains(needle))
            .unwrap_or_else(|| {
                panic!(
                    "{needle} is missing from page 1; the page has: {:?}",
                    boxes.iter().map(|b| b.text.as_str()).collect::<Vec<_>>()
                )
            })
    };
    let caption = find("CAPTION-TEXT");
    let row1 = find("ROW1-TEXT");
    let row2 = find("ROW2-TEXT");
    let after = find("AFTER-TABLE");

    // `td { height: 1em }` is a floor: the second row starts a line below the
    // first, not on top of it.
    assert!(
        row2.y >= row1.y + row1.height * 0.9,
        "the declared cell height collapsed the rows: row1 y={} h={}, row2 y={}",
        row1.y,
        row1.height,
        row2.y
    );
    // The caption sits above the table, not dropped.
    assert!(
        caption.y + caption.height <= row1.y + 1.0,
        "the caption should be above the first row: caption y={} h={}, row1 y={}",
        caption.y,
        caption.height,
        row1.y
    );
    // The paragraph after the table starts below it.
    assert!(
        after.y >= row2.y + row2.height * 0.9,
        "the paragraph was pulled into the table: row2 y={} h={}, after y={}",
        row2.y,
        row2.height,
        after.y
    );
}

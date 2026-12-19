// Regression guard for glyph rasterization cost.
//
// The rasterizer used to be `fontdue::Font::from_bytes`, which outlines every
// glyph in the font while parsing it. For a CJK font (NotoSansCJKsc: 16 MB,
// ~65k glyphs) that measured 307 MB of RSS and 0.63 s for a single page,
// which is an instant OOM on a 256 MB Kindle PW2 — the device showed
// `Out of memory: Kill process ... (reader.lua)` right after the first page
// that used the CJK fallback font.
//
// Rasterization now goes through `skrifa` (table directory only, glyphs
// outlined on demand), so a page of Chinese text must stay far below that.

use std::path::PathBuf;

use cre_lib::{Document, DocumentOptions};

use crate::common;

fn cjk_font() -> PathBuf {
    common::font(common::CJK)
}

fn page_options(font: PathBuf, font_size: f32) -> DocumentOptions {
    DocumentOptions {
        width: 400,
        height: 300,
        layout_height: 10_000,
        page_margin: 16.0,
        font_size,
        font_path: Some(font),
        ..Default::default()
    }
}

fn peak_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find(|line| line.starts_with("VmHWM:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or(0)
}

#[test]
fn cjk_page_rasters_without_whole_font_parse() {
    let font = cjk_font();
    let dir = common::temp_dir("cjk-render");
    let html = dir.join("cjk.html");
    std::fs::write(
        &html,
        "<html><body><p>你好世界，这是一个测试。First page of Chinese text, \
         用来确认字形栅格化不会一次性解析整个字体文件。</p></body></html>",
    )
    .unwrap();

    let options = DocumentOptions {
        width: 600,
        height: 800,
        page_margin: 32.0,
        ..page_options(font, 20.0)
    };
    let before = peak_kb();
    let mut doc = Document::with_options(&html, &options).unwrap();
    let bitmap = doc.render_page(1).unwrap();
    let after = peak_kb();

    let ink = bitmap.data.iter().filter(|value| **value < 128).count();
    assert!(ink > 100, "expected rendered glyphs, got {ink} dark pixels");

    let growth = after.saturating_sub(before);
    assert!(
        growth < 120_000,
        "rasterizing one page grew the peak RSS by {growth} kB; \
         the rasterizer must not parse whole fonts up front"
    );
}

#[test]
fn unicode_outlines_still_render_in_a_cjk_font() {
    let font = cjk_font();
    let dir = common::temp_dir("cjk-render");
    let html = dir.join("cjk-outlines.html");
    std::fs::write(&html, "<html><body><p>漢字かなカナ</p></body></html>").unwrap();
    let options = page_options(font, 40.0);
    let mut doc = Document::with_options(&html, &options).unwrap();
    let bitmap = doc.render_page(1).unwrap();
    let ink = bitmap.data.iter().filter(|value| **value < 128).count();
    assert!(ink > 200, "expected CJK glyphs on the page, got {ink}");
}

#[test]
fn latin_text_renders_with_the_same_pipeline() {
    let font = common::font(common::SERIF);
    let dir = common::temp_dir("cjk-render");
    let html = dir.join("latin.html");
    std::fs::write(
        &html,
        "<html><body><p>Handgloves WOAH 1234</p></body></html>",
    )
    .unwrap();
    let options = page_options(font, 28.0);
    let mut doc = Document::with_options(&html, &options).unwrap();
    let bitmap = doc.render_page(1).unwrap();
    let ink = bitmap.data.iter().filter(|value| **value < 128).count();
    assert!(ink > 200, "expected Latin glyphs on the page, got {ink}");
}

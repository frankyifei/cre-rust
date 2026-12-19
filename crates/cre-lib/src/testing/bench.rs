//! Phase 0 micro-benchmarks for the engine-port plan.
//!
//! These measure the four hot paths the plan compares every phase against:
//! opening plus layout (with `CRE_LAYOUT_PROFILE=1`, which also reports the
//! per-chunk line-collection time), XPointer generation and parsing, `hit_test`
//! and `word_at`, and a single-page render. One run prints the resident-byte
//! breakdown from `Document::memory_breakdown` and the open-time
//! `MemoryReport`.
//!
//! They are `#[ignore]` tests, statistics over many in-process iterations, and
//! are driven by `scripts/engine_baseline.sh`, which repeats every test and
//! takes the median. Run in release: a debug layout is roughly 20x slower.
//!
//! Book: `CRE_BENCH_BOOK`, default `fixtures/koreader-test-data/leaves.epub`.
//! Font: `CRE_BENCH_FONT`, default the bundled `fixtures/fonts/DejaVuSerif.ttf`.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::{Document, DocumentOptions, PagePosition};

fn book_path() -> PathBuf {
    std::env::var_os("CRE_BENCH_BOOK")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/koreader-test-data/leaves.epub")
        })
}

fn options() -> DocumentOptions {
    let font = std::env::var_os("CRE_BENCH_FONT")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::testing::fixture_font("DejaVuSerif.ttf"));
    DocumentOptions {
        font_path: Some(font),
        fallback_font_paths: vec![crate::testing::fixture_font("DroidSansFallbackFull.ttf")],
        ..Default::default()
    }
}

fn open() -> Document {
    let options = options();
    let mut document = Document::with_options_exact(book_path(), &options)
        .unwrap_or_else(|error| panic!("open bench book {:?}: {error:#}", book_path()));
    document
        .ensure_layout_complete()
        .expect("layout bench book");
    document
}

/// Up to `count` pages spread evenly over the book, 1-based.
fn spread(page_count: usize, count: usize) -> Vec<usize> {
    if page_count <= count {
        return (1..=page_count).collect();
    }
    let step = page_count.div_ceil(count);
    (1..=page_count).step_by(step).collect()
}

fn summary(name: &str, samples: &mut [u64]) {
    // libtest writes its `test ...` progress without a newline, so start on a
    // fresh line: the baseline script reads these lines by prefix.
    if samples.is_empty() {
        println!("\nbench {name} n=0");
        return;
    }
    samples.sort_unstable();
    let at = |quantile: f64| {
        let index = ((samples.len() as f64 * quantile) as usize).min(samples.len() - 1);
        samples[index] as f64 / 1000.0
    };
    println!(
        "\nbench {name} n={} min_us={:.3} p50_us={:.3} p90_us={:.3} max_us={:.3}",
        samples.len(),
        samples[0] as f64 / 1000.0,
        at(0.5),
        at(0.9),
        at(1.0),
    );
}

#[test]
#[ignore = "benchmark: run through scripts/engine_baseline.sh"]
fn bench_open() {
    let started = Instant::now();
    let document = open();
    let open_ms = started.elapsed().as_secs_f64() * 1000.0;
    let source_bytes = std::fs::metadata(book_path())
        .map(|meta| meta.len())
        .unwrap_or(0);
    let breakdown = document.memory_breakdown();
    let report = crate::support::memory_report::measure(&document.sources, source_bytes, 0);
    println!(
        "bench open_ms={open_ms:.3} pages={} chunks={}",
        document.page_count(),
        breakdown.chunk_count
    );
    println!(
        "bench memory source_bytes={} compressed_source_bytes={} placeheld_images={} \
         chunk_count={} laid_out_chunks={} page_count={} page_meta_bytes={} line_entries={} \
         xpointer_bytes={} anchor_entries={} glyph_cache_bytes={} page_bitmap_bytes={} \
         active_line_boxes={} active_text_nodes={} font_bytes={} resource_cache_bytes={} \
         pinned_bytes={} svg_cache_bytes={} page_map_source_bytes={}",
        breakdown.source_bytes,
        breakdown.compressed_source_bytes,
        breakdown.placeheld_images,
        breakdown.chunk_count,
        breakdown.laid_out_chunks,
        breakdown.page_count,
        breakdown.page_meta_bytes,
        breakdown.line_entries,
        breakdown.xpointer_bytes,
        breakdown.anchor_entries,
        breakdown.glyph_cache_bytes,
        breakdown.page_bitmap_bytes,
        breakdown.active_line_boxes,
        breakdown.active_text_nodes,
        breakdown.font_bytes,
        breakdown.resource_cache_bytes,
        breakdown.pinned_bytes,
        breakdown.svg_cache_bytes,
        breakdown.page_map_source_bytes,
    );
    println!(
        "bench report need={} dom_bytes={} index_bytes={} stored_bytes={} html_bytes={} \
         largest_chunk={} reserve={}",
        report.need,
        report.dom_bytes,
        report.index_bytes,
        report.stored_bytes,
        report.html_bytes,
        report.largest_chunk,
        report.reserve,
    );
    // Process RSS is diagnostic only: it moves with the machine, so it is kept
    // out of the accounted-bytes line that gate G5 compares exactly.
    println!("bench rss resident={:?}", report.resident);
}

#[test]
#[ignore = "benchmark: run through scripts/engine_baseline.sh"]
fn bench_xpointer() {
    let document = open();
    let pages = spread(document.page_count(), 64);
    let mut generate = Vec::new();
    let mut parse = Vec::new();
    for page in pages {
        for _ in 0..5 {
            let started = Instant::now();
            let xpointer = document.xpointer_from_page(page).expect("xpointer");
            generate.push(started.elapsed().as_nanos() as u64);
            let started = Instant::now();
            let target = document.page_from_xpointer(&xpointer).expect("page");
            parse.push(started.elapsed().as_nanos() as u64);
            assert!(target <= document.page_count());
        }
    }
    summary("xpointer_generate", &mut generate);
    summary("xpointer_parse", &mut parse);
}

#[test]
#[ignore = "benchmark: run through scripts/engine_baseline.sh"]
fn bench_interaction() {
    let document = open();
    let pages = spread(document.page_count(), 32);
    let mut hits = Vec::new();
    let mut words = Vec::new();
    for page in pages {
        let boxes = document.page_text_boxes(page).expect("boxes");
        let Some(first) = boxes.first() else {
            continue;
        };
        let position = PagePosition {
            page,
            x: first.x + first.width / 2.0,
            y: first.y + first.height / 2.0,
        };
        for _ in 0..4 {
            let started = Instant::now();
            let _ = document.hit_test(position).expect("hit");
            hits.push(started.elapsed().as_nanos() as u64);
            let started = Instant::now();
            let _ = document.word_at(position).expect("word");
            words.push(started.elapsed().as_nanos() as u64);
        }
    }
    summary("hit_test", &mut hits);
    summary("word_at", &mut words);
}

#[test]
#[ignore = "benchmark: run through scripts/engine_baseline.sh"]
fn bench_render() {
    let mut document = open();
    let pages = spread(document.page_count(), 8);
    let mut renders = Vec::new();
    for page in pages {
        let started = Instant::now();
        let bitmap = document.render_page(page).expect("render");
        renders.push(started.elapsed().as_nanos() as u64);
        assert!(!bitmap.data.is_empty());
    }
    summary("render_page", &mut renders);
}

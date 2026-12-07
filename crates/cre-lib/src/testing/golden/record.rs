//! Builds one golden record.
//!
//! The per-book golden file holds one JSON line per settings entry. The line
//! has two views: the contract view (page numbers, XPointers, text digests,
//! every f32 as `to_bits`) and a separate `blitz_only` block for values that
//! contain engine node ids. From Phase 1 on the contract view must also hold
//! for any replacement engine; the Blitz block only has to stay identical under
//! the Blitz adapter.
//!
//! Only this module and `golden::corpus` know how a book is opened, so the
//! harness never leaks engine types into the tests themselves.

use std::path::Path;

use super::corpus::{self, Book, Setting};
use super::json::Value;
use super::sha256;
use crate::{Document, DocumentOptions, PagePosition, TextBox};

/// Opens one corpus book for one settings entry.
///
/// `CRE_AVAILABLE_MB` is process-wide, so the golden tests must run without
/// parallel tests (`--test-threads=1`); it is restored right after the open.
pub(crate) fn open(book: &Book, setting: Setting) -> anyhow::Result<Document> {
    let path = corpus::book_path(book).expect("caller checked the book exists");
    let options = corpus::options(setting);
    let previous = std::env::var_os("CRE_AVAILABLE_MB");
    match setting.available_mb() {
        Some(mb) => unsafe { std::env::set_var("CRE_AVAILABLE_MB", mb.to_string()) },
        None => unsafe { std::env::remove_var("CRE_AVAILABLE_MB") },
    }
    let opened = if setting == Setting::Lazy {
        open_lazy(&path, &options)
    } else {
        Document::with_options_exact(&path, &options)
    };
    match previous {
        Some(value) => unsafe { std::env::set_var("CRE_AVAILABLE_MB", value) },
        None => unsafe { std::env::remove_var("CRE_AVAILABLE_MB") },
    }
    let mut document = opened?;
    document.ensure_layout_complete()?;
    Ok(document)
}

fn open_lazy(path: &Path, options: &DocumentOptions) -> anyhow::Result<Document> {
    let mut document = Document::with_options_lazy(path, options)?;
    let started = std::time::Instant::now();
    while document.has_background_layout() {
        if document.drain_background_layouts() {
            continue;
        }
        if started.elapsed() > std::time::Duration::from_secs(180) {
            anyhow::bail!("lazy open did not finish within 180 s");
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    Ok(document)
}

pub(crate) fn record(document: &mut Document, book: &Book, setting: Setting) -> String {
    let page_count = document.page_count();

    let mut xpointers = Vec::with_capacity(page_count);
    for page in 1..=page_count {
        xpointers.push(match document.xpointer_from_page(page) {
            Ok(xpointer) => xpointer,
            Err(error) => format!("ERROR {error:#}"),
        });
    }

    let chunk_count = document.sources.len();
    let chunk_starts: Vec<usize> = (0..chunk_count)
        .map(|chunk| document.page_table.first_page(chunk))
        .collect();
    let bitmap_pages = sample_pages(page_count, &chunk_starts);
    let interaction_pages: Vec<usize> = if page_count <= 100 {
        (1..=page_count).collect()
    } else {
        bitmap_pages.clone()
    };

    let line_table = line_table_hash(document, chunk_count);
    let bitmaps = bitmaps_value(document, &bitmap_pages);
    let samples = samples_value(document, book, &xpointers, &interaction_pages);
    let search = search_value(document);
    let toc = toc_value(document, book);

    let entry = Value::Obj(vec![
        ("book", Value::str(book.id)),
        ("settings", Value::str(setting.name())),
        ("pages", Value::UInt(page_count as u64)),
        ("page_xpointers", strings_value(&xpointers)),
        ("toc", toc),
        ("bitmaps", bitmaps),
        ("samples", samples),
        ("search", search),
        (
            "blitz_only",
            Value::Obj(vec![("line_table_sha256", Value::str(line_table))]),
        ),
    ]);
    let mut out = String::new();
    entry.write(&mut out);
    out.push('\n');
    out
}

/// Pages whose bitmap is hashed: the first pages, the last pages, a few fixed
/// pseudo-random picks (fixed seed, so the choice does not move between runs)
/// and the first page of the chunks that fit, so chunk activation is covered.
fn sample_pages(page_count: usize, chunk_starts: &[usize]) -> Vec<usize> {
    use std::collections::BTreeSet;

    let mut pages = BTreeSet::new();
    if page_count <= 12 {
        for page in 1..=page_count {
            pages.insert(page);
        }
        return pages.into_iter().collect();
    }
    for page in 1..=4 {
        pages.insert(page);
    }
    pages.insert(page_count);
    pages.insert(page_count - 1);
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..6 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let page = 1 + (state >> 33) as usize % page_count;
        pages.insert(page);
    }
    for start in chunk_starts.iter().take(6) {
        if (1..=page_count).contains(start) {
            pages.insert(*start);
        }
    }
    pages.into_iter().collect()
}

fn line_table_hash(document: &Document, chunk_count: usize) -> String {
    let mut bytes = Vec::new();
    for chunk in 0..chunk_count {
        let Some(layout) = document.page_table.layout(chunk) else {
            continue;
        };
        bytes.extend_from_slice(&(chunk as u64).to_le_bytes());
        bytes.extend_from_slice(&(layout.lines.len() as u64).to_le_bytes());
        for line in &layout.lines {
            bytes.extend_from_slice(&line.block.as_raw().to_le_bytes());
            bytes.extend_from_slice(&line.offset.to_le_bytes());
            bytes.extend_from_slice(&(line.page as u64).to_le_bytes());
        }
    }
    sha256::hex_bytes(&bytes)
}

fn bitmaps_value(document: &mut Document, pages: &[usize]) -> Value {
    let mut entries = Vec::with_capacity(pages.len());
    for page in pages {
        let entry = match document.render_page(*page) {
            Ok(bitmap) => Value::Obj(vec![
                ("page", Value::UInt(*page as u64)),
                ("width", Value::UInt(u64::from(bitmap.width))),
                ("height", Value::UInt(u64::from(bitmap.height))),
                ("sha256", Value::str(sha256::hex_bytes(&bitmap.data))),
            ]),
            Err(error) => Value::Obj(vec![
                ("page", Value::UInt(*page as u64)),
                ("error", Value::str(format!("{error:#}"))),
            ]),
        };
        entries.push(entry);
    }
    Value::Arr(entries)
}

fn toc_value(document: &Document, book: &Book) -> Value {
    let entries = document.toc();
    Value::Arr(
        entries
            .iter()
            .map(|entry| {
                Value::Obj(vec![
                    ("title", title_value(&entry.title, book)),
                    ("depth", Value::UInt(entry.depth as u64)),
                    (
                        "page",
                        match entry.page {
                            Some(page) => Value::UInt(page as u64),
                            None => Value::Null,
                        },
                    ),
                ])
            })
            .collect(),
    )
}

fn title_value(title: &str, book: &Book) -> Value {
    if book.private {
        text_digest(title)
    } else {
        Value::str(title)
    }
}

fn samples_value(document: &Document, book: &Book, xpointers: &[String], pages: &[usize]) -> Value {
    let mut entries = Vec::with_capacity(pages.len());
    for page in pages {
        let boxes = document.page_text_boxes(*page).unwrap_or_default();
        let text = document
            .page_text(*page)
            .map(|text| text_value(&text, book.private))
            .unwrap_or_else(error_value);
        let points = points_value(document, book, *page, &boxes);
        let selection = selection_value(document, book, *page, &boxes);
        let navigation = navigation_value(document, *page, xpointers.get(page - 1));
        let dense = dense_value(document, *page, &boxes);
        entries.push(Value::Obj(vec![
            ("page", Value::UInt(*page as u64)),
            ("text", text),
            ("boxes", boxes_value(&boxes, book.private)),
            ("points", points),
            ("selection", selection),
            ("navigation", navigation),
            ("dense", dense),
        ]));
    }
    Value::Arr(entries)
}

fn push_rect_bits(bytes: &mut Vec<u8>, rect: &TextBox) {
    bytes.extend_from_slice(&(rect.page as u64).to_le_bytes());
    for value in [rect.x, rect.y, rect.width, rect.height] {
        bytes.extend_from_slice(&value.to_bits().to_le_bytes());
    }
}

fn push_text(bytes: &mut Vec<u8>, text: &str) {
    bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
    bytes.extend_from_slice(text.as_bytes());
}

/// Denser interaction sampling for the text-interaction phase: five points
/// across every line of the page, recording the full hit_test and word_at
/// result (text, f32 bits, XPointers) as a per-line digest. Hashed, not
/// expanded, so the golden does not grow with the corpus.
fn dense_value(document: &Document, page: usize, boxes: &[TextBox]) -> Value {
    let mut lines = Vec::with_capacity(boxes.len());
    for (index, box_) in boxes.iter().enumerate() {
        let mut bytes = Vec::new();
        let mut points = 0u32;
        for fraction in [0.1f32, 0.3, 0.5, 0.7, 0.9] {
            let x = box_.x + box_.width * fraction;
            let y = box_.y + box_.height / 2.0;
            let position = PagePosition { page, x, y };
            bytes.extend_from_slice(&x.to_bits().to_le_bytes());
            bytes.extend_from_slice(&y.to_bits().to_le_bytes());
            match document.hit_test(position).ok().flatten() {
                Some(hit) => {
                    bytes.push(1);
                    push_text(&mut bytes, &hit.text);
                    bytes.extend_from_slice(&(hit.page as u64).to_le_bytes());
                    push_text(&mut bytes, &hit.text_position.to_xpointer());
                    push_rect_bits(&mut bytes, &hit.rect);
                    match hit.link {
                        Some(link) => {
                            bytes.push(1);
                            push_text(&mut bytes, &link);
                        }
                        None => bytes.push(0),
                    }
                }
                None => bytes.push(0),
            }
            match document.word_at(position).ok().flatten() {
                Some(word) => {
                    bytes.push(1);
                    push_text(&mut bytes, &word.text);
                    push_text(&mut bytes, &word.xpointer_range.to_xpointer());
                    bytes.extend_from_slice(&(word.rects.len() as u64).to_le_bytes());
                    for rect in &word.rects {
                        push_rect_bits(&mut bytes, rect);
                    }
                }
                None => bytes.push(0),
            }
            points += 1;
        }
        lines.push(Value::Obj(vec![
            ("line", Value::UInt(index as u64)),
            ("rect", rect_value(box_)),
            ("points", Value::UInt(points as u64)),
            ("sha256", Value::str(sha256::hex_bytes(&bytes))),
        ]));
    }
    Value::Arr(lines)
}

fn points_value(document: &Document, book: &Book, page: usize, boxes: &[TextBox]) -> Value {
    let mut points = Vec::new();
    if let Some(first) = boxes.first() {
        points.push((
            "first-line",
            PagePosition {
                page,
                x: first.x + first.width / 2.0,
                y: first.y + first.height / 2.0,
            },
        ));
    }
    if boxes.len() > 1
        && let Some(last) = boxes.last()
    {
        points.push((
            "last-line",
            PagePosition {
                page,
                x: last.x + last.width / 2.0,
                y: last.y + last.height / 2.0,
            },
        ));
    }
    points.push((
        "page-edge",
        PagePosition {
            page,
            x: document.page_width().saturating_sub(1) as f32,
            y: document.page_height().saturating_sub(1) as f32,
        },
    ));

    let entries = points
        .into_iter()
        .map(|(where_, position)| {
            let hit = document
                .hit_test(position)
                .ok()
                .flatten()
                .map(|hit| {
                    Value::Obj(vec![
                        ("text", text_value(&hit.text, book.private)),
                        ("page", Value::UInt(hit.page as u64)),
                        ("position", Value::str(hit.text_position.to_xpointer())),
                        ("rect", rect_value(&hit.rect)),
                        ("link", Value::opt_str(hit.link)),
                    ])
                })
                .unwrap_or(Value::Null);
            let word = document
                .word_at(position)
                .ok()
                .flatten()
                .map(|word| {
                    Value::Obj(vec![
                        ("text", text_value(&word.text, book.private)),
                        ("range", Value::str(word.xpointer_range.to_xpointer())),
                        ("rects", rects_value(&word.rects)),
                    ])
                })
                .unwrap_or(Value::Null);
            Value::Obj(vec![
                ("where", Value::str(where_)),
                ("x", Value::bits(position.x)),
                ("y", Value::bits(position.y)),
                ("hit", hit),
                ("word", word),
            ])
        })
        .collect();
    Value::Arr(entries)
}

fn selection_value(document: &Document, book: &Book, page: usize, boxes: &[TextBox]) -> Value {
    let (Some(first), Some(last)) = (boxes.first(), boxes.last()) else {
        return Value::Null;
    };
    if boxes.len() == 1 || *first == *last {
        return Value::Null;
    }
    let start = PagePosition {
        page,
        x: first.x + first.width / 2.0,
        y: first.y + first.height / 2.0,
    };
    let end = PagePosition {
        page,
        x: last.x + last.width / 2.0,
        y: last.y + last.height / 2.0,
    };
    match document.selection(start, end) {
        Ok(Some(selection)) => Value::Obj(vec![
            ("text", text_value(&selection.text, book.private)),
            ("range", Value::str(selection.xpointer_range.to_xpointer())),
            ("rects", rects_value(&selection.rects)),
        ]),
        Ok(None) => Value::Null,
        Err(error) => error_value(error),
    }
}

fn navigation_value(document: &Document, page: usize, xpointer: Option<&String>) -> Value {
    let Some(xpointer) = xpointer.filter(|value| !value.starts_with("ERROR ")) else {
        return Value::Null;
    };
    let roundtrip = document
        .page_from_xpointer(xpointer)
        .map(|target| Value::UInt(target as u64))
        .unwrap_or_else(error_value);
    let option = |result: anyhow::Result<Option<String>>| {
        result.map(Value::opt_str).unwrap_or_else(error_value)
    };
    Value::Obj(vec![
        ("start", Value::str(xpointer.clone())),
        ("page", Value::UInt(page as u64)),
        ("roundtrip", roundtrip),
        ("next_char", option(document.next_visible_char(xpointer))),
        ("prev_char", option(document.prev_visible_char(xpointer))),
        (
            "next_word_start",
            option(document.next_visible_word_start(xpointer)),
        ),
        (
            "prev_word_end",
            option(document.prev_visible_word_end(xpointer)),
        ),
    ])
}

fn search_value(document: &Document) -> Value {
    let mut entries = Vec::new();
    for query in ["the", "\u{7684}"] {
        entries.push(match document.find_text(query) {
            Ok(hits) => {
                let ranges: Vec<String> = hits
                    .iter()
                    .map(|hit| hit.xpointer_range.to_xpointer())
                    .collect();
                let pages: Vec<String> = hits.iter().map(|hit| hit.page.to_string()).collect();
                Value::Obj(vec![
                    ("query", Value::str(query)),
                    ("count", Value::UInt(hits.len() as u64)),
                    ("ranges", strings_value(&ranges)),
                    ("pages", strings_value(&pages)),
                ])
            }
            Err(error) => Value::Obj(vec![
                ("query", Value::str(query)),
                ("error", Value::str(format!("{error:#}"))),
            ]),
        });
    }
    Value::Arr(entries)
}

fn boxes_value(boxes: &[TextBox], private: bool) -> Value {
    let edge = |box_: Option<&TextBox>| match box_ {
        Some(box_) => Value::Obj(vec![
            ("text", text_value(&box_.text, private)),
            ("rect", rect_value(box_)),
        ]),
        None => Value::Null,
    };
    Value::Obj(vec![
        ("count", Value::UInt(boxes.len() as u64)),
        ("first", edge(boxes.first())),
        ("last", edge(boxes.last())),
    ])
}

fn rect_value(rect: &TextBox) -> Value {
    Value::Obj(vec![
        ("page", Value::UInt(rect.page as u64)),
        ("x", Value::bits(rect.x)),
        ("y", Value::bits(rect.y)),
        ("width", Value::bits(rect.width)),
        ("height", Value::bits(rect.height)),
    ])
}

fn rects_value(rects: &[TextBox]) -> Value {
    if rects.len() <= 16 {
        return Value::Arr(rects.iter().map(rect_value).collect());
    }
    let mut bytes = Vec::with_capacity(rects.len() * 20);
    for rect in rects {
        for value in [rect.x, rect.y, rect.width, rect.height] {
            bytes.extend_from_slice(&value.to_bits().to_le_bytes());
        }
        bytes.extend_from_slice(&(rect.page as u64).to_le_bytes());
    }
    Value::Obj(vec![
        ("count", Value::UInt(rects.len() as u64)),
        ("sha256", Value::str(sha256::hex_bytes(&bytes))),
        (
            "first",
            Value::Arr(rects.iter().take(3).map(rect_value).collect()),
        ),
        (
            "last",
            Value::Arr(rects.iter().rev().take(3).rev().map(rect_value).collect()),
        ),
    ])
}

fn strings_value(values: &[String]) -> Value {
    let joined: usize = values.iter().map(|value| value.len() + 1).sum();
    if joined <= 4096 {
        return Value::Arr(values.iter().cloned().map(Value::Str).collect());
    }
    let mut bytes = Vec::with_capacity(joined);
    for value in values {
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(b'\n');
    }
    Value::Obj(vec![
        ("count", Value::UInt(values.len() as u64)),
        ("sha256", Value::str(sha256::hex_bytes(&bytes))),
        (
            "first",
            Value::Arr(values.iter().take(3).cloned().map(Value::Str).collect()),
        ),
        (
            "last",
            Value::Arr(
                values
                    .iter()
                    .rev()
                    .take(3)
                    .rev()
                    .cloned()
                    .map(Value::Str)
                    .collect(),
            ),
        ),
    ])
}

fn text_value(text: &str, private: bool) -> Value {
    if private {
        text_digest(text)
    } else {
        let head: String = text.chars().take(64).collect();
        Value::Obj(vec![
            ("length", Value::UInt(text.chars().count() as u64)),
            ("sha256", Value::str(sha256::hex_str(text))),
            ("head", Value::str(head)),
        ])
    }
}

fn text_digest(text: &str) -> Value {
    Value::Obj(vec![
        ("length", Value::UInt(text.chars().count() as u64)),
        ("sha256", Value::str(sha256::hex_str(text))),
    ])
}

fn error_value(error: anyhow::Error) -> Value {
    Value::Obj(vec![("error", Value::str(format!("{error:#}")))])
}

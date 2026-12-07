//! The golden master tests themselves.
//!
//! `golden_master` compares (or regenerates, with `UPDATE_GOLDEN=1`) every
//! book's JSONL file byte for byte. `golden_determinism` generates the whole
//! corpus three times in memory and requires identical output; it is the
//! Phase 0 self-check for threads, hash order and font drift.
//!
//! Both tests are `#[ignore]` so the normal workspace suite stays fast. They
//! must run alone because `CRE_AVAILABLE_MB` is process-wide.

use std::path::{Path, PathBuf};

use super::corpus;
use super::record;

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn generate_all() -> Vec<(String, String)> {
    let mut books = Vec::new();
    for book in corpus::BOOKS {
        if corpus::book_path(book).is_none() {
            eprintln!(
                "golden: skipping {} ({} not found under {})",
                book.id,
                book.file,
                corpus::corpus_root().display()
            );
            continue;
        }
        let mut content = String::new();
        for setting in corpus::settings_for(book) {
            let mut document = record::open(book, setting).unwrap_or_else(|error| {
                panic!("golden {} / {}: {error:#}", book.id, setting.name())
            });
            content.push_str(&record::record(&mut document, book, setting));
        }
        books.push((book.id.to_string(), content));
    }
    books
}

#[test]
#[ignore = "golden master: run scripts/engine_golden.sh (UPDATE_GOLDEN=1 regenerates)"]
fn golden_master() {
    let update = std::env::var_os("UPDATE_GOLDEN").is_some();
    if update && std::env::var_os("CI").is_some() {
        panic!("UPDATE_GOLDEN must never be set in CI");
    }
    let directory = golden_dir();
    if update {
        std::fs::create_dir_all(&directory).expect("create tests/golden");
    }

    let mut compared = 0usize;
    let mut problems = Vec::new();
    for (id, content) in generate_all() {
        let path = directory.join(format!("{id}.jsonl"));
        if update {
            std::fs::write(&path, &content)
                .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
            eprintln!("golden: wrote {}", path.display());
            continue;
        }
        let expected = match std::fs::read_to_string(&path) {
            Ok(expected) => expected,
            Err(error) => {
                problems.push(format!(
                    "{}: {error} (run UPDATE_GOLDEN=1 scripts/engine_golden.sh)",
                    path.display()
                ));
                continue;
            }
        };
        compared += 1;
        if expected != content {
            problems.push(first_difference(&path, &expected, &content));
        }
    }
    if !update {
        assert!(
            compared > 0,
            "golden master compared no books; is the corpus available?"
        );
        assert!(
            problems.is_empty(),
            "golden master mismatch:\n{}",
            problems.join("\n")
        );
    }
}

#[test]
#[ignore = "three full golden runs; run through scripts/engine_golden.sh determinism"]
fn golden_determinism() {
    let first = generate_all();
    assert!(!first.is_empty(), "golden determinism compared no books");
    let second = generate_all();
    let third = generate_all();
    for (index, (id, first_content)) in first.iter().enumerate() {
        let (second_id, second_content) = &second[index];
        let (third_id, third_content) = &third[index];
        assert_eq!(id, second_id);
        assert_eq!(id, third_id);
        if first_content != second_content {
            panic!(
                "golden determinism: run 2 differs for {id}: {}",
                first_difference(Path::new(id.as_str()), first_content, second_content)
            );
        }
        if first_content != third_content {
            panic!(
                "golden determinism: run 3 differs for {id}: {}",
                first_difference(Path::new(id.as_str()), first_content, third_content)
            );
        }
    }
}

fn first_difference(path: &Path, expected: &str, actual: &str) -> String {
    let limit = expected.len().min(actual.len());
    let mut offset = limit;
    for index in 0..limit {
        if expected.as_bytes()[index] != actual.as_bytes()[index] {
            offset = index;
            break;
        }
    }
    let line = expected.as_bytes()[..offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1;
    let line_start = expected[..offset].rfind('\n').map(|at| at + 1).unwrap_or(0);
    let column = offset - line_start + 1;
    format!(
        "{}: line {line}, column {column} (byte {offset})\n  expected: {}\n  actual:   {}",
        path.display(),
        window(expected, offset),
        window(actual, offset),
    )
}

fn window(text: &str, offset: usize) -> String {
    let start = floor_boundary(text, offset.saturating_sub(80));
    let end = ceil_boundary(text, (offset + 80).min(text.len()));
    text[start..end].replace(['\n', '\r'], " ")
}

fn floor_boundary(text: &str, mut index: usize) -> usize {
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_boundary(text: &str, mut index: usize) -> usize {
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

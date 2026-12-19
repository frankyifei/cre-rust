//! Shared helpers for the integration test modules.
//!
//! The modules are compiled into one test binary (see `tests/all.rs`), so a
//! fixture path, a bundled font or a scratch directory is defined once here
//! instead of being copied into every test file.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cre_lib::DocumentOptions;

pub const SERIF: &str = "DejaVuSerif.ttf";
pub const SANS: &str = "DejaVuSans.ttf";
pub const MONO: &str = "DejaVuSansMono.ttf";
pub const CJK: &str = "DroidSansFallbackFull.ttf";

fn manifest_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

/// A book from the repository-wide `fixtures/koreader-test-data` directory.
pub fn book(name: &str) -> PathBuf {
    manifest_dir()
        .join("../../fixtures/koreader-test-data")
        .join(name)
}

/// A small fixture under `crates/cre-lib/tests/fixtures`.
pub fn fixture(name: &str) -> PathBuf {
    manifest_dir().join("tests/fixtures").join(name)
}

/// A font bundled under `fixtures/fonts`.
pub fn font(name: &str) -> PathBuf {
    let path = manifest_dir().join("../../fixtures/fonts").join(name);
    assert!(
        path.exists(),
        "missing required test font: {} (run tests from a full checkout)",
        path.display()
    );
    path
}

/// Panic when a required fixture is missing, naming the path.
pub fn require(path: &Path) {
    assert!(
        path.exists(),
        "missing required fixture: {}",
        path.display()
    );
}

/// A book from `fixtures/koreader-test-data` that must be present.
pub fn require_book(name: &str) -> PathBuf {
    let path = book(name);
    require(&path);
    path
}

/// The standard 600x800, 18px page at the default 32px margin.
pub fn serif_options() -> DocumentOptions {
    text_options(&font(SERIF))
}

/// The default page options with the given reader font.
pub fn text_options(font_path: &Path) -> DocumentOptions {
    DocumentOptions {
        font_path: Some(font_path.to_path_buf()),
        ..Default::default()
    }
}

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

/// A fresh scratch directory, unique to this process and call.
///
/// Two `cargo test` runs (or two tests in parallel) never share a directory,
/// so leftovers from an earlier run cannot satisfy a later test's assertions.
pub fn temp_dir(name: &str) -> PathBuf {
    let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("cre-{name}-{}-{sequence}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch directory");
    dir
}

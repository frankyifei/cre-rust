//! Test-only harnesses that need crate-private access.
//!
//! The micro-benchmarks, engine contracts, page-window consistency guard and
//! text-only engine all read crate internals that an integration test cannot reach, and
//! none of them is part of the product build. They live together here so the
//! crate root stays narrow (deslop wide-directory) and `#[cfg(test)]` keeps
//! them out of release builds.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

mod bench;
mod contracts;
mod page_window_consistency;
mod text_only;

/// A font bundled under `fixtures/fonts`; panics if it is missing.
pub(crate) fn fixture_font(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/fonts")
        .join(name);
    assert!(
        path.exists(),
        "missing required test font: {} (run tests from a full checkout)",
        path.display()
    );
    path
}

/// A book from the repository-wide `fixtures/koreader-test-data` directory.
pub(crate) fn fixture_book(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/koreader-test-data")
        .join(name)
}

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

/// A fresh scratch directory, unique to this process and call.
pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("cre-{name}-{}-{sequence}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch directory");
    dir
}

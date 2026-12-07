//! Test-only harnesses that need crate-private access.
//!
//! The golden master, the micro-benchmarks and the page-window consistency
//! guard all read crate internals that an integration test cannot reach, and
//! none of them is part of the product build. They live together here so the
//! crate root stays narrow (deslop wide-directory) and `#[cfg(test)]` keeps
//! them out of release builds.

mod bench;
mod contracts;
mod golden;
mod page_window_consistency;
mod text_only;

//! Golden master and characterization harness for the engine-port refactor.
//!
//! Phase 0 of
//! `docs/cre-rust_Rendering_Engine_Replaceability_Implementation_Plan_(English).md`
//! freezes the current observable behaviour before any refactor commit lands.
//! The per-book JSONL files under `tests/golden/` are the reference: a later
//! phase that changes any page number, XPointer, glyph bitmap or interaction
//! rectangle shows up as a byte difference and is rolled back, not accepted.
//!
//! The harness lives inside the crate (instead of `tests/`) because the
//! blitz-only block hashes the internal line table, which is not reachable
//! through the public API. It is compiled only for tests and adds nothing to
//! the product build.
//!
//! Running:
//!
//! ```text
//! scripts/engine_golden.sh              # verify
//! UPDATE_GOLDEN=1 scripts/engine_golden.sh   # regenerate (never in CI)
//! scripts/engine_golden.sh determinism  # three-run stability self-check
//! ```
//!
//! The script runs the release profile: the large books are roughly twenty
//! times slower in a debug build, and goldens are never mixed between profiles.
//!
//! Corpus: `crates/cre-lib/tests/fixtures` plus `fixtures/koreader-test-data`;
//! `CRE_GOLDEN_CORPUS` points the second root at a directory holding private
//! books (they are never copied into the repository). Missing books are
//! skipped. Fonts: `CRE_GOLDEN_FONT` and `CRE_GOLDEN_FALLBACK_FONTS` pin the
//! faces; system font discovery stays off (`system_fonts: false`).

pub(crate) mod corpus;
mod json;
mod record;
mod sha256;
mod tests;

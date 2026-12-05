# Refactor progress

Last updated: 2026-12-06 (automated `cre-rust-refactor-p8-monitor` run).

Authoritative plan: [`REFACTOR_PLAN.md`](REFACTOR_PLAN.md). Status below is
derived from the code, the allowlist and the test suite, not from plan wording.

## Completed phases

- **Phase 0 — guardrails.** CI with fmt/clippy/test/armv7/deslop
  (`1fbc08c`), baseline allowlist of 56 diagnostics (`80254b0`), FFI safety
  notes (`184c964`), MSRV raised to the pinned toolchain (`ac2740b`).
- **Phase 1 — `PageTable`.** Query-only page/chunk interface, opaque
  `PageMeta`, chunk values moved to `chunk.rs`; the `page_table <-> lib`
  import cycle is gone (`47171c1`). 56 -> 54 diagnostics.
- **Phase 4 (partial, out of order).** The two `cre-book` cycles were closed
  ahead of Phase 2 (`5edb770`, `821bf81`, progress commits `18a7f2f`,
  `5099bff`). This run finished the container leaks: `Pdb::name`, EPUB
  manifest/resource-provider/cache entries and `PaintCache::scratch` are behind
  methods (`6423996`, `c5e53f0`, `8561a52`, `428804b`).
- **Phase 2 (partial).** The `document <-> layout <-> render` cycle and the
  cre-lib tangle are gone (`cedce62`, `176f239`). The facade split moved
  text/navigation/low-level helpers and unit tests out of `lib.rs`
  (`8d4d7bf`, `0729a23`, `a7b3e78`); this run moved font loading into
  `font_support.rs` (`c646e23`) and made `Document::metadata`, `toc` and
  `document_page_map` return owned snapshots, closing the last `Document`
  field leaks (`2524152`).

## Current phase

**Phase 2 — `Document` cycle and the cre-lib facade.** Remaining work: the
public `Document` impl and `create_document` still live in `lib.rs` (1,381
lines); `document.rs` is 2,192 lines (target < 2,000); `cre-lib/src/` has 29
entries (target < 15) and `cre-lib/tests/` has 19 (Phase 7). Neither blocks
behaviour; the remaining diagnostics are tracked in `.deslop-please.allow`.

## Baseline at the start of this run

- Working tree clean at start; HEAD `12f7416`.
- `.deslop-please.allow`: 49 diagnostics (plus 2 comment lines);
  raw diagnostics: 49 (40 field-leak, 5 long-file, 2 wide-directory,
  1 tangle, 1 shallow-module).

## This run

- `6423996`: `Pdb::name` became private with a `name()` accessor used by
  cre-kf8/cre-mobi (49 -> 48 diagnostics).
- `c5e53f0`: `ResourceCache::entries` hidden behind `cached_len()`,
  `entry_count()` and `get()` (48 -> 47).
- `8561a52`: `EpubBook::cover_image_path()` and `font_faces_in_stylesheets()`
  moved the last manifest/resource-provider reads into cre-epub (47 -> 45).
- `428804b`: `PaintCache::finish_gray_scratch()` folded the gray conversion
  and pixmap parking into the cache; no caller touches `scratch` (45 -> 44).
- `2524152`: `Document::metadata()`, `toc()` and `document_page_map()` return
  owned snapshots; call sites and tests bind the values where needed
  (44 -> 41).
- `c646e23`: font path resolution, `FontBlob`, mmap loaders and font-context
  construction moved from the facade into `font_support.rs`; public re-exports
  and function bodies unchanged (41 diagnostics, no new entries).
- Final gates all green after every commit and at HEAD: `cargo fmt --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace` (327 tests, 45 groups, zero failures),
  `deslop-please --allow .deslop-please.allow` (raw count 41: 31 field-leak,
  5 long-file, 2 wide-directory, 1 tangle, 1 shallow-module; no module cycles).
- Real-book checks: golden page counts (3.epub), cross-consumer consistency
  (juliet.epub), first-line baseline (jk.epub) via `page_window_consistency`
  (6/6); MOBI (`can.mobi`, 190 pages/79 TOC entries) and KF8
  (`01.羅馬不是一天造成的 v1.3 - 副本.azw3`, 161 pages/44 TOC entries) open
  and render through `cre-render` with intact metadata/TOC.

## Next step

Keep splitting `lib.rs` and `document.rs` along the open/query/settings seams
(`Document` impl first, then `create_document`), then group small modules into
`document/` to clear `wide-directory crates/cre-lib/src/`. Note: the MathML
tangle is not resolved by renaming `render_children`; direct sibling calls are
what the linter detects, and converting all of them to `render_node` would
introduce unbounded recursion. Phase 5 needs a real star-shaped rewrite
(renderer context with fragment-returning handlers), not a mechanical rename.
Only Phase 2/7 structural moves and Phase 5's real rewrite should reduce the
allowlist further; do not add new suppressions.

## Blockers

None that change behaviour. Undecided design questions in plan section
9 do not block the facade split. The MathML tangle needs a genuine rewrite
(see above) before its allowlist entry can be removed.

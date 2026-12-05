# Refactor progress

Last updated: 2026-12-05 (automated `cre-rust-refactor-p8-monitor` run, third pass).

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
  `5099bff`).

## Current phase

**Phase 2 — `Document` cycle and the cre-lib facade.** All three sides
of the `document <-> layout <-> render` cycle are gone (`cedce62`) and the
`Document/ChunkLayoutPass/ChunkLayoutWork` tangle was resolved earlier
(`176f239`). This run continued the facade split with five focused commits:
`3e2535d` (DOM/page helpers), `9aefddb` (duplicate removal), `40c3ea5`
(SVG/image cache), and `74843a5` (MathML fences). `lib.rs` fell from 4 579 to
2 778 lines (target < 1 000), and `cre-lib/src/` now has 25 entries (target
< 15), so the facade work still has several steps left.

## Baseline at the start of this run

- Working tree clean at start; HEAD `c06b86e`.
- `.deslop-please.allow`: 50 entries (down from 56); raw diagnostics: 50.
- `cre-lib/src/lib.rs`: 4 579 lines; `cre-lib/src/`: 19 entries.
- Open design questions (plan section 9): PageView borrow vs copy (Q2),
  hiding `Tag`/`Exth`/`MobiHeader` (Q3), one engine module vs a separate
  crate (Q4), and which phases need a review branch (Q5). Q1 and the phase
  order were already reviewed and accepted.

## This run

- `26429e8`: reset the progress record for the facade split.
- `3e2535d`: moved line collection, page-box snapshots, image-area
  accounting, word/href lookup and page lookup into `dom.rs`, `geometry.rs`,
  `hyperlinks.rs`, `image_boxes.rs` and `page_boxes.rs`, keeping crate-root
  re-exports unchanged.
- `9aefddb`: removed the duplicate helper copies accidentally left in
  `lib.rs` by the first move; each helper now has one definition.
- `40c3ea5`: moved SVG rasterisation, inline-SVG compatibility and image
  caches into `svg.rs`, re-exporting the two public SVG functions.
- `74843a5`: moved post-layout MathML fence fitting and base-style marker
  helpers into `mathml.rs`.
- Final gates all green: `cargo fmt --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace` (45 test-result
  groups, zero failures), `deslop-please --allow .deslop-please.allow`.
  Real-book verification: 3.epub 234 pages at font 14 and 519 at font 22,
  juliet.epub 362 pages at font 22; cross-consumer consistency green.
  Raw diagnostic count stayed at 50: this run is behaviour-preserving
  structural work, not allowlist reduction.

## Next step

Continue the facade split with one focused commit per move: move the word and
text-navigation helpers into `text.rs`/`navigate.rs`, then the format
detection and font-context helpers into `open.rs`/`fonts_support.rs`, and
group the small modules into a `document/` directory. The goal is a thin
`lib.rs` re-export facade (< 1 000 lines), `document.rs` < 2 000 lines and
< 15 entries in `cre-lib/src/`. Keep crate-root re-exports unchanged at each
step and reduce the allowlist where a phase actually closes a diagnostic.

## Blockers

None that change behaviour. Undecided design questions in plan section
9 do not block the facade split.

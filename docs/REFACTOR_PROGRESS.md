# Refactor progress

Last updated: 2026-12-05 (automated `cre-rust-refactor-p8-monitor` run).

Authoritative plan: [`REFACTOR_PLAN.md`](REFACTOR_PLAN.md). Status below is
derived from the code, the allowlist and the test suite, not from plan wording.

## Completed phases

- **Phase 0 — guardrails.** CI with fmt/clippy/test/armv7/deslop
  (`1fbc08c`), baseline allowlist of 56 diagnostics (`80254b0`), FFI safety
  notes (`184c964`), MSRV raised to the pinned toolchain (`ac2740b`).
- **Phase 1 — `PageTable`.** Query-only page/chunk interface, opaque
  `PageMeta`, chunk values moved to `chunk.rs`; the `page_table <-> lib`
  import cycle is gone (`47171c1`). 56 -> 54 diagnostics.

## Current phase

**Phase 2 — `Document` cycle and the cre-lib facade.** Step 1 (extract
`ViewGeometry` / `LayoutParams`) landed in `5bb54ce`. Remaining: move
orchestration out of `layout.rs`/`render.rs`, replace
`ChunkLayoutPass::new(&Document)` with a `ChunkLayoutContext`, and split
`lib.rs` into a `document/` module tree. The `document <-> layout <-> render`
module cycle and the `Document`/pass/work tangle are still present at HEAD.

Phase 4 step 3 (`cre-book` module cycles) landed in `5edb770` and
`821bf81`: both cycles are gone, so only the cre-lib cycle remains. The
allowlist is down from 56 to 52 entries.

## Baseline at this run

- HEAD: `821bf81`, clean working tree.
- `.deslop-please.allow`: 52 entries (down from 56).
- `cre-lib/src/lib.rs`: 5 047 lines (target < 1 000).
- Open design questions (plan section 9): PageView borrow vs copy (Q2),
  hiding `Tag`/`Exth`/`MobiHeader` (Q3), one engine module vs a separate
  crate (Q4), and which phases need a review branch (Q5). Q1 and the phase
  order were already reviewed and accepted.

## This run

- `0636996`: recorded the phase status.
- `5edb770`: moved the available-memory probe into `memory.rs`, making `chunk -> memory` one-way; also closed a `LayoutParams::geometry` field leak introduced by the previous phase-2 commit.
- `821bf81`: moved `normalize_page_images` into a new `plate` module so `images` no longer writes through `ResourceSource`; the remaining dependency is one-way. Both cycle entries were removed from the allowlist.
- Gates: fmt, clippy, workspace tests and deslop all pass. Real-book check with `3.epub` (golden page counts and consumer consistency) passes.

## Next step

Continue Phase 2: move the layout orchestration (`ensure_layout`/`ensure_page_layout`/`drain_background_layouts`) into one layer, replace `ChunkLayoutPass::new(&Document)` with a `ChunkLayoutContext`, and split `lib.rs` into a `document/` module tree. Break the `document -> layout -> render -> document` cycle and the Document/pass/work tangle, then lower the ratchet again. Run the real-book pagination checks after each commit.

## Blockers

None. Undecided design questions above do not block this step.

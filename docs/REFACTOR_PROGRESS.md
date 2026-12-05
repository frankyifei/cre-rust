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

**Phase 2 — `Document` cycle and the cre-lib facade.** Step 1
(`ViewGeometry` / `LayoutParams`) landed in `5bb54ce`. Phase 4 step 3
(`cre-book` cycles) landed in `5edb770` and `821bf81`. The remaining work
is to move layout orchestration behind one layer, give `ChunkLayoutPass` a
context instead of `&Document`, and split `lib.rs` into a `document/` tree.
At the start of this run the `document <-> layout <-> render` cycle and the
`Document` / pass / work tangle were still present, and `lib.rs` was 5 047
lines.

## Baseline at this run

- HEAD: `18a7f2f`, clean working tree.
- `.deslop-please.allow`: 52 entries (down from 56).
- `cre-lib/src/lib.rs`: 5 047 lines (target < 1 000).
- Open design questions (plan section 9): PageView borrow vs copy (Q2),
  hiding `Tag`/`Exth`/`MobiHeader` (Q3), one engine module vs a separate
  crate (Q4), and which phases need a review branch (Q5). Q1 and the phase
  order were already reviewed and accepted.

## Previous run

- `0636996`: recorded the phase status.
- `5edb770`: moved the available-memory probe into `memory.rs`, making
  `chunk -> memory` one-way; also closed a `LayoutParams::geometry` field leak
  introduced by the previous phase-2 commit.
- `821bf81`: moved `normalize_page_images` into a new `plate` module so
  `images` no longer writes through `ResourceSource`; the remaining dependency
  is one-way. Both cycle entries were removed from the allowlist.

## Next step

Continue Phase 2: move the geometry-only `Document` wrappers
(`chunk_margins`, `layout_options_for_chunk`, `fixed_size`,
`fixed_page_transform`, `fixed_page_rect`) to the value types in `layout.rs`
and call `view_geometry()` at the render/text use sites. This removes the
`render -> document` leg of the cycle without changing behaviour. Then move
the remaining orchestration and replace `ChunkLayoutPass::new(&Document)`
with a `ChunkLayoutContext`, before splitting `lib.rs`. Lower the ratchet
once the diagnostics are actually gone. Run the real-book pagination checks
after each commit.

## Blockers

None. Undecided design questions above do not block this step.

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

Phase 4 step 3 (`cre-book` module cycles) is independent of Phase 2 and is
the next low-risk step; it clears two of the three module-cycle diagnostics.

## Baseline at this run

- HEAD: `5bb54ce`, clean working tree.
- `.deslop-please.allow`: 56 entries (no ratchet reduction yet in this run).
- `cre-lib/src/lib.rs`: 5 047 lines (target < 1 000).
- Open design questions (plan section 9): PageView borrow vs copy (Q2),
  hiding `Tag`/`Exth`/`MobiHeader` (Q3), one engine module vs a separate
  crate (Q4), and which phases need a review branch (Q5). Q1 and the phase
  order were already reviewed and accepted.

## Next step

Break `cre_book::chunk <-> memory` by moving the available-memory probe into
`memory.rs` and making `chunk.rs` depend on `memory` only; break
`cre_book::images <-> resources` by keeping the bytes-level image estimate in
`images.rs` and having `resources.rs` call it there. Remove both entries from
the allowlist, verify `chunk_budgets` test matrix is unchanged, then run all
four phase gates.

## Blockers

None. Undecided design questions above do not block this step.

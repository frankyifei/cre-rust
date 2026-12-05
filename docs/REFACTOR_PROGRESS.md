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
- **Phase 4 (partial, out of order).** The two `cre-book` cycles were closed
  ahead of Phase 2 (`5edb770`, `821bf81`, progress commits `18a7f2f`,
  `5099bff`).

## Current phase

**Phase 2 — `Document` cycle and the cre-lib facade.** The
`Document/ChunkLayoutPass/ChunkLayoutWork` tangle, the `layout <-> render`
leg and the `layout -> document` leg are already resolved (allowlist
56 -> 50). What remains is one `document <-> layout` module cycle:
`document.rs` calls `layout::Document::ensure_layout`, while `layout.rs`
uses the `Document` methods `prefers_lazy_open`, `view_geometry`,
`layout_params`, `rebuild_font_context` and `layout_context`. Free-function
extraction of the geometry helpers was attempted and reverted (`3e268bb`,
`bc7149e`, `04026ca`) because it created a deslop tangle; the final seam
must move an orchestration boundary, not just move methods. Splitting
`lib.rs` into a `document/` module tree is still pending: it is 5 051
lines against a target of < 1 000.

## Baseline at this run

- Working tree clean at start; HEAD `04026ca`.
- `.deslop-please.allow`: 50 entries (down from 56); `deslop-please
  --allow` exits 0. Raw diagnostic count: 50.
- `cre-lib/src/lib.rs`: 5 051 lines (target < 1 000); `cre-lib/src/`:
  18 entries (target < 15).
- Open design questions (plan section 9): PageView borrow vs copy (Q2),
  hiding `Tag`/`Exth`/`MobiHeader` (Q3), one engine module vs a separate
  crate (Q4), and which phases need a review branch (Q5). Q1 and the phase
  order were already reviewed and accepted.

## This run

- Refreshed this progress record from the actual code, allowlist and
  `deslop-please` output before making any code change.

## Next step

Break the remaining `document <-> layout` cycle by making `document` the
single orchestration layer: move the `Document` impl blocks still in
`layout.rs` (lazy open, relayout, background layout, `ensure_layout`) into
`document.rs`, leaving `layout.rs` with only free layout functions and
`ChunkLayoutPass`. Verify that deslop reports no cycle or new tangle;
lower the ratchet entry if the cycle disappears. Then split `lib.rs` by
the existing seams and lower the remaining ratchet entries as they are
fixed. Real-book pagination checks after each commit.

## Blockers

None that change behaviour. Free-function extraction of `view_geometry`
and `layout_params` creates a deslop tangle with `Document`, so it was
reverted: the final cycle needs an orchestration move, not a mechanical
method-to-function move. Undecided design questions above do not block
this step.

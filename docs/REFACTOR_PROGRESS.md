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
(`ViewGeometry` / `LayoutParams`) landed in `5bb54ce`; Phase 4 step 3
(`cre-book` cycles) landed in `5edb770` and `821bf81`. This run closed the
`Document`/pass/work tangle, the `layout <-> render` leg and the
`layout -> document` leg of the module cycle. What remains is a two-module
`document <-> layout` cycle: the constructor in `document.rs` calls
`layout::ensure_layout`, while layout helpers read the settings held by
`Document`. Splitting `lib.rs` into a `document/` module tree is also still
pending; `lib.rs` remains around 5 000 lines against a target of 1 000.

## Baseline at this run

- HEAD at run end: the revert commit below, clean working tree.
- `.deslop-please.allow`: 50 entries (down from 56).
- `cre-lib/src/lib.rs`: about 5 000 lines (target < 1 000).
- Open design questions (plan section 9): PageView borrow vs copy (Q2),
  hiding `Tag`/`Exth`/`MobiHeader` (Q3), one engine module vs a separate
  crate (Q4), and which phases need a review branch (Q5). Q1 and the phase
  order were already reviewed and accepted.

## This run

- `5099bff`: refreshed the progress record.
- `b64a228`: moved chunk geometry resolution from `Document` wrappers to
  `ViewGeometry` / `LayoutParams` at the call sites.
- `116fa49`: added `StageTimer::reset` and removed the `StageTimer::last`
  allowlist entry (52 -> 51).
- `b0f2200`: gave layout passes an owned `ChunkLayoutContext` snapshot.
- `176f239`: resolved the snapshot in the document layer; the
  `Document`/pass/work tangle is gone (51 -> 50).
- `6484361`: moved active-chunk installation from `render.rs` to
  `layout.rs`, breaking the `layout -> render` cycle leg.
- `e4d1136`: made the view/geometry helpers layout functions, breaking the
  `layout -> document` cycle leg. The final gate pass showed that this
  introduced a new helper tangle, so it was reverted in a follow-up commit:
- `3e268bb`: restore `Document::view_geometry` and
  `Document::layout_params` while keeping the font-context rebuild on
  `Document`; the module cycle is down to one entry and no new tangle is
  reported.
- All code commits were checked with fmt, clippy `-D warnings`, the workspace
  tests and the 3.epub/juliet.epub golden and consistency tests.

## Next step

Break the final `document <-> layout` cycle by moving the open-time
orchestration into one module: have `document` construct a resolved settings
snapshot (or have `layout` call a narrow settings accessor), so neither
side calls into the other. Then split `lib.rs` into `document/open`,
`document/query`, `document/settings`, `document/render`, `document/nav`
and lower the ratchet when diagnostics actually disappear. Real-book
pagination checks after each commit.

## Blockers

None that change behaviour. Free-function extraction of `view_geometry` and
`layout_params` creates a deslop tangle with `Document`, so it was reverted:
the final cycle needs a different seam (a resolved settings value or a single
orchestration module), not a mechanical method-to-function move. Undecided
design questions above do not block this step.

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

**Phase 2 — `Document` cycle and the cre-lib facade.** All three sides
of the `document <-> layout <-> render` cycle are now gone: `cedce62`
moved the pass, worker, pagination and all `Document` layout
orchestration into `document.rs`, leaving `layout.rs` with only the
resolved geometry and settings snapshot. The
`Document/ChunkLayoutPass/ChunkLayoutWork` tangle was resolved earlier
(`176f239`). The remaining Phase 2 work is the facade split:
`lib.rs` is still 5 051 lines (target < 1 000) and `document.rs` grew
to 2 190 lines, so both need a `document/` / facade module tree;
`cre-lib/src/` still has 18 entries (target < 15).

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

- `242cba3`: refreshed the progress record from the actual code,
  allowlist and deslop output.
- `cedce62`: moved the layout pass, worker, pagination and all layout
  orchestration from `layout.rs` into `document.rs`. The last
  `module-cycle` diagnostic is gone (raw 50 diagnostics, now 50
  allowlist entries: the cycle entry was removed and a new
  `document.rs` long-file entry was added for the moved code).
- Final gates: fmt, clippy `-D warnings`, workspace tests (with 3.epub
  golden page counts and 3.epub/juliet.epub consumer consistency),
  deslop allow mode all green; working tree clean.

## Next step

Split the facade: group `lib.rs` and the now 2 190-line `document.rs`
into `document/open`, `document/query`, `document/settings`,
`document/render`, `document/nav` plus a thin `lib.rs` re-export
facade, aiming at < 1 000 lines for `lib.rs` and < 15 entries in
`cre-lib/src/`. Update the long-file allowlist entries only when a
split actually removes them. Real-book pagination checks after each
commit.

## Blockers

None that change behaviour. Undecided design questions in plan section
9 do not block the facade split.

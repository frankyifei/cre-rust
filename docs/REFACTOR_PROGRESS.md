# Refactor progress

Last updated: 2026-12-05 (automated `cre-rust-refactor-p8-monitor` run, second pass).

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
`lib.rs` is down to 4 579 lines (target < 1 000) and `document.rs` is
2 192 lines, so both still need a `document/` / facade module tree;
`cre-lib/src/` holds 19 entries (target < 15).

## Baseline at this run

- Working tree clean at start; HEAD `126e7cc`.
- `.deslop-please.allow`: 50 entries (down from 56); `deslop-please
  --allow` exits 0. Raw diagnostic count: 50.
- `cre-lib/src/lib.rs`: 5 051 lines (target < 1 000); `cre-lib/src/`:
  18 entries (target < 15).
- Open design questions (plan section 9): PageView borrow vs copy (Q2),
  hiding `Tag`/`Exth`/`MobiHeader` (Q3), one engine module vs a separate
  crate (Q4), and which phases need a review branch (Q5). Q1 and the phase
  order were already reviewed and accepted.

## This run

- Verified at start: clean tree, HEAD `126e7cc`, 50 raw diagnostics and
  50 allowlist entries, `deslop-please --allow` green, `cargo fmt --check`
  green. Phase 0, Phase 1, both `cre-book` cycles and the whole
  document/layout/render cycle are complete in code.
- `b24bb34`: moved the CSS/HTML compatibility rewrites out of the 5 051-line
  facade into `style.rs`, re-exported them from the crate root so `net.rs`
  and the crate tests keep working, and moved their unit tests next to the
  code. Pure move; `lib.rs` drops to 4 579 lines, still above the
  2 000-line target.
- Final gates: fmt, clippy `-D warnings`, workspace tests (with 3.epub
  golden page counts and 3.epub/juliet.epub consumer consistency),
  deslop allow mode all green; working tree clean.

## Next step

Continue the facade split: move the remaining SVG/font helpers and the
page-box helpers into `svg.rs`, `fonts_support.rs` and `page_boxes.rs`;
move the `Document` query block into `document/query.rs` and the box
helpers used by XPointer/table handling into `dom.rs`. The goal is a
thin `lib.rs` re-export facade (< 1 000 lines), `document.rs` < 2 000
lines and < 15 entries in `cre-lib/src/`. Each move is a separate
commit with the crate-root re-exports kept unchanged.

## Blockers

None that change behaviour. Undecided design questions in plan section
9 do not block the facade split.

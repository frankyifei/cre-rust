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
of the `document <-> layout <-> render` cycle are gone (`cedce62`) and the
`Document/ChunkLayoutPass/ChunkLayoutWork` tangle was resolved earlier
(`176f239`). This run continued the facade split with three focused commits:
`8d4d7bf` (text/navigation helpers), `0729a23` (low-level helpers), and
`a7b3e78` (unit tests). `lib.rs` fell from 2,778 to 1,488 lines and no longer
appears in the long-file diagnostics. The facade still holds the public
`Document` impl and the chunk/format-opening path; `cre-lib/src/` has 28
entries (target < 15) and `document.rs` is 2,192 lines (target < 2,000), so
Phase 2 is not complete yet.

## Baseline at the start of this run

- Working tree clean at start; HEAD `04ea9c5`.
- `.deslop-please.allow`: 50 entries (down from 56); raw diagnostics: 50.
- `cre-lib/src/lib.rs`: 2,778 lines; `cre-lib/src/`: 26 entries.
- Open design questions (plan section 9): PageView borrow vs copy (Q2),
  hiding `Tag`/`Exth`/`MobiHeader` (Q3), one engine module vs a separate
  crate (Q4), and which phases need a review branch (Q5). Q1 and the phase
  order were already reviewed and accepted.

## This run

- `8d4d7bf`: moved line-joining, word-scanning and cursor-stepping helpers
  into `text.rs`/`navigate.rs`, the href splitter into `hyperlinks.rs`, and
  format/font-path/cover helpers into a new `open.rs`.
- `0729a23`: moved author-style stripping into `style.rs`, image placement
  and page-fit preparation into `svg.rs`, page-length conversion into
  `render.rs`, the memory reserve into `memory_report.rs`, and RSS/arena
  trimming into a new `process_memory.rs`.
- `a7b3e78`: moved five unit-test groups into `style.rs`/`svg.rs`; the
  crate-root `long-file` diagnostic is gone, so the allowlist was tightened
  50 -> 49. All moved function bodies and tests are unchanged.
- Final gates all green: `cargo fmt --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace` (327 tests, 45
  result groups, zero failures), `deslop-please --allow .deslop-please.allow`.
  Raw diagnostic count is 49 (40 field-leak, 5 long-file, 2 wide-directory,
  1 tangle, 1 shallow-module; no module cycles).

## Next step

Group the small modules into a `document/` (or `support/`) directory to clear
the wide-directory diagnostic, and split the remaining `Document` impl and
`document.rs` (> 2,000 lines) along the open/render/query seams. Continue with
one focused commit per move, keeping crate-root re-exports unchanged. Only
Phase 4/5/6 diagnostics (container leaks, MathML tangle, paint split) should
reduce the allowlist further; do not add new suppressions.

## Blockers

None that change behaviour. Undecided design questions in plan section
9 do not block the facade split.

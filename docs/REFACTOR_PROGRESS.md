# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run, Phase 4
cre-pdb shallow module cleared; Phase 8 re-baseline complete).

Authoritative plan: REFACTOR_PLAN.md. Status below is derived from the code,
the allowlist and the test suite, not from plan wording.

## Completed phases

- Phase 0 -- guardrails: CI, allowlist baseline, FFI safety notes, MSRV.
- Phase 1 -- PageTable query interface and broken page_table/lib cycle.
- Phase 2 -- Document/layout/render cycle and cre-lib tangle removed, facade
  split, 19 integration tests grouped.
- Phase 3 -- cre-lua FFI boundary and Doc interface (34 -> 4 field leaks).
- Phase 4 -- container crates: EPUB split, book cycles removed, cre-pdb deepened
  and the final shallow-module diagnostic cleared.
- Phase 5 -- MathML single dispatcher and module split; tangle and long-file
  diagnostics gone.
- Phase 6 -- cre-paint facade split; long-file diagnostic gone.
- Phase 7 -- integration tests grouped (done early with Phase 2).
- Phase 8 -- ratchet re-baselined: .deslop-please.allow is empty and all
  Section 8 targets are met (cycle 0, tangle 0, field-leak 0, shallow-module 0,
  wide-directory 0, long-file 0).

## Baseline at the start of this run

- Working tree clean, HEAD 2028dc3, branch main.
- .deslop-please.allow: one entry, `shallow-module cre_pdb` (33 of 65 functions
  exposed), the last diagnostic of the 56-item Phase 0 baseline.
- Baseline fmt/clippy/test/deslop gates green.

## Current phase

None: all phases through Phase 8 are complete. The refactor plan target end
state is met and the ratchet is empty. Future monitor runs should do lightweight
checks only and stop modifying code.

## This run (commits)

- ee8c27c - refactor(pdb): hide container identity fields behind Pdb.
- 12be40f - refactor(pdb): keep EXTH parsing inside the container.
- 4e99a4d - refactor(pdb): put format parsing behind Pdb queries.
- 785726f - refactor(pdb): expose header metadata through MobiHeader queries.
- ba675c1 - refactor(readers): use Pdb queries for headers, text and tables.
- 939fd3c - refactor(ratchet): clear the final shallow-module allowance.

Design note: the linter counted 16 exposed things and 33 shown functions. Pages
use the trait-object seam `MapResources(Arc<dyn ResourceIndex>)` in cre-book, so
BookResources cannot be made private without breaking the public book API. The
diagnostic was cleared by moving the reader-facing questions (identity,
metadata, signature, text, INDX) onto Pdb/MobiHeader and removing the readers
direct use of the format free functions. No caller-facing API signature changed.

End-of-run gates at HEAD 939fd3c, all green: `cargo fmt --check`,
`cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace` (327 passed, 0 failed), `deslop-please --allow
.deslop-please.allow` (0 diagnostics, empty allowlist). Working tree clean.

## Next step

None. If a future change adds a new diagnostic or regresses a phase, address it
in a focused commit; otherwise continue monitoring without code changes.

## Blockers

- None. Plan section 9 questions were resolved/accepted in ef8e645.

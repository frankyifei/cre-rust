# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run, Phase 6 completed).

Authoritative plan: REFACTOR_PLAN.md. Status below is derived from the code,
the allowlist and the test suite, not from plan wording.

## Completed phases

- Phase 0 -- guardrails: CI, allowlist baseline, FFI safety notes, MSRV.
- Phase 1 -- PageTable query interface and broken page_table/lib cycle.
- Phase 2 -- Document/layout/render cycle and cre-lib tangle removed, facade
  split, 19 integration tests grouped.
- Phase 3 -- cre-lua FFI boundary and Doc interface (34 -> 4 field leaks).
- Phase 4 -- book cycles and container accessors; cre-pdb shallow module and
  cre-epub long file remain.
- Phase 5 -- MathML single dispatcher and module split; tangle and long-file
  diagnostics gone.
- Phase 7 -- integration tests grouped (done early with Phase 2).

## Baseline at the start of this run

- Working tree clean, HEAD f6a1df8, branch main.
- .deslop-please.allow: 3 diagnostics -- shallow-module cre_pdb, long-file
  crates/cre-epub/src/lib.rs (4,227 lines), long-file crates/cre-paint/src/lib.rs
  (3,830 lines).
- Baseline gates at HEAD all green: fmt --check, clippy --workspace
  --all-targets -D warnings, test --workspace, deslop-please --allow.

## Current phase

Phase 6 (cre-paint) completed. The 3,830-line lib.rs is now a 1,907-line facade
plus raster.rs, glyphs.rs, images.rs and masks.rs; PaintCache keeps its scratch
pixmap behind methods; the module graph stays acyclic (no new deslop cycle).
The public API is unchanged through facade re-exports.

## This run

- 2323403 - docs: record phase 6 start and baseline gates.
- 4b6aedd - refactor(paint): split facade into glyph, image and mask modules;
  long-file diagnostic removed, allowlist 3 -> 2.

End-of-run gates at HEAD 4b6aedd, all green: fmt --check, clippy
--workspace --all-targets -D warnings, test --workspace, deslop-please
--allow (2 remaining entries). The 34 cre-paint pixel tests and the
configured real-EPUB consistency/golden tests pass; the working tree is clean.

## Next step

Phase 4 leftovers and then Phase 8: deepen cre-pdb so the shallow-module
diagnostic clears, split the 4,227-line cre-epub/src/lib.rs below 2,000 lines,
then regenerate the allowlist and check the Section 8 target table.

## Blockers

None. Plan section 9 questions were resolved/accepted in ef8e645 and do not
block Phase 6.

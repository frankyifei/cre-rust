# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run, Phase 6 start).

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

Phase 6 (cre-paint split), not started this run. Goal: split the 3,830-line
lib.rs into raster/glyph/image modules behind a facade, move PaintCache scratch
behind methods, keep pixel tests unchanged and remove the long-file allowlist
entry. Phase 4 shallow-module and cre-epub long-file issues remain for Phase 8.

## Next step

Create a paint/image module with a purely mechanical move of a self-contained
block (image decoding/fitting first), leaving the public API intact. Verify with
the full gates, then remove the paint allowlist entry once lib.rs is under
2,000 lines.

## Blockers

None. Plan section 9 questions were resolved/accepted in ef8e645 and do not
block Phase 6.

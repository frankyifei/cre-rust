# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run, Phase 4
EPUB module split completed; Phase 4 cre-pdb shallow module remains).

Authoritative plan: REFACTOR_PLAN.md. Status below is derived from the code,
the allowlist and the test suite, not from plan wording.

## Completed phases

- Phase 0 -- guardrails: CI, allowlist baseline, FFI safety notes, MSRV.
- Phase 1 -- PageTable query interface and broken page_table/lib cycle.
- Phase 2 -- Document/layout/render cycle and cre-lib tangle removed, facade
  split, 19 integration tests grouped.
- Phase 3 -- cre-lua FFI boundary and Doc interface (34 -> 4 field leaks).
- Phase 5 -- MathML single dispatcher and module split; tangle and long-file
  diagnostics gone.
- Phase 6 -- cre-paint facade split; long-file diagnostic gone.
- Phase 7 -- integration tests grouped (done early with Phase 2).
- Phase 4 (partial) -- EPUB long-file debt cleared: the container crate is now
  split into chunk.rs, html.rs, resources.rs, toc.rs and tests.rs; the crate
  root is 891 lines and the long-file allowlist entry is removed.

## Baseline at the start of this run

- Working tree clean, HEAD 67e6480, branch main.
- .deslop-please.allow: 2 diagnostics -- shallow-module cre_pdb and long-file
  crates/cre-epub/src/lib.rs (4,227 lines).
- Baseline fmt/clippy/test/deslop gates all green.

## Current phase

Phase 4 (container crates). The EPUB half is complete; `shallow-module cre_pdb`
is the only remaining allowlist entry (33 of 65 functions exposed). The public
`cre_pdb` types (`Pdb`, `MobiHeader`, `Exth`, `Index`, `IndexEntry`,
`Encoding`, `BookResources`, helpers) are used directly by both cre-kf8 and
cre-mobi, so clearing it requires a coordinated reader-side API migration, not
a mechanical file move. No risky change was left uncommitted.

## This run (commits)

- 588b93f - refactor(cre-epub): move OPF and navigation parsing into toc module.
- 02ab9ed - refactor(cre-epub): move spine rewriting into html module.
- f8532e2 - refactor(cre-epub): move chunk assembly into chunk module; the builder
  receives the HTML head through a callback, avoiding a deslop tangle.
- bd6bfd2 - refactor(cre-epub): move lazy resource provider into resources module.
- 950c7ef - refactor(cre-epub): move crate-root tests into a tests module;
  long-file diagnostic gone, allowlist entry removed.
- ae1b9af - fix(cre-epub): keep LazyResource public for cross-crate callers.

End-of-run gates at HEAD ae1b9af, all green: `cargo fmt --check`,
`cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`, `deslop-please --allow .deslop-please.allow`
(1 allowed entry, no new diagnostics). Working tree clean.

## Next step

Finish Phase 4: narrow `cre-pdb`'s public surface so `shallow-module cre_pdb`
clears. Introduce deeper `Pdb` queries (or a `mobi` facade module) and migrate
cre-kf8/cre-mobi off direct `MobiHeader`/`Index` field access; keep behaviour and
public signatures stable where the plan does not require a change. After that,
Phase 8: regenerate the allowlist and check the Section 8 target table.

## Blockers

- `shallow-module cre_pdb` needs a coordinated change across cre-pdb, cre-mobi
  and cre-kf8; it was not safe to leave half-done in an automated run.
- Plan section 9 questions were resolved/accepted in ef8e645 and do not block.

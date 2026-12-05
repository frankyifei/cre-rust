# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run, Phase 5 tangle removed).

Authoritative plan: REFACTOR_PLAN.md. Status below is derived from the code,
the allowlist and the test suite, not from plan wording.

## Completed phases

- Phase 0 - guardrails. CI with fmt/clippy/test/armv7/deslop (1fbc08c),
  baseline allowlist of 56 diagnostics (80254b0), FFI safety notes (184c964),
  MSRV raised to the pinned toolchain (ac2740b).
- Phase 1 - PageTable. Query-only page/chunk interface, opaque PageMeta,
  chunk values moved to chunk.rs; the page_table/lib import cycle is gone
  (47171c1). 56 -> 54 diagnostics.
- Phase 2 (completed). The document/layout/render cycle and the cre-lib tangle
  are gone (cedce62, 176f239). The facade split moved helpers, tests and font
  loading out of lib.rs (8d4d7bf, 0729a23, a7b3e78, c646e23); Document::metadata,
  toc and document_page_map return owned snapshots (2524152); document queries,
  open, lifecycle and layout passes live in document/ (1bc2a5c, 05d416a);
  sibling modules are grouped under document/, paint/, pagination/, reading/
  and support/ (03e9643, db90f8a); ViewGeometry is resolved once per reading
  pass (9b1dec5); the 19 integration tests are grouped under eight entries
  (3b98b8d). lib.rs is 891 lines and cre-lib/src has 14 entries.
- Phase 3 (mostly complete). The FFI surface moved into ffi/ with one
  catch_unwind shim, metatable validation and callback borrow release
  (6e24b2f, b3feefd); registries and adapters split by concern (6e24b2f);
  Doc field-writing helpers moved onto Doc (54dc5be). 34 -> 4 field leaks;
  allowlist 41 -> 12 (b268cc4). Remaining: four cre-lua field leaks
  (inner, font_face, font_family, font_path) and long file at 1,209 lines
  (the 1,000-line goal is not met).
- Phase 4 (mostly complete). Both cre-book cycles were closed (5edb770,
  821bf81); Pdb::name, EPUB manifest/resource-provider/cache entries and
  PaintCache::scratch are behind methods (6423996, c5e53f0, 8561a52,
  428804b). Remaining: cre-pdb shallow-module (33/65) and the cre-epub
  4,227-line file.
- Phase 5 (mostly complete). render_element is the only MathML dispatcher;
  dispatch_node now injects itself as a DispatchFn into layout handlers, so
  the 14-function handler/dispatcher tangle is gone (059a97d). The 2,954-line
  lib.rs was split into font.rs, metrics.rs, render.rs and tests.rs with a
  229-line facade (ac278b8). Remaining: render.rs is 2,077 lines, above the
  2,000-line goal.
- Phase 7 (completed early with Phase 2). cre-lib/tests has eight entries
  after grouping (3b98b8d).

## Baseline at the start of this run

- Working tree clean, HEAD e5093f1.
- .deslop-please.allow: 5 diagnostics (1 MathML tangle, cre-pdb shallow-module,
  three long files: cre-epub 4,227; cre-mathml 2,954; cre-paint 3,830).
- deslop-please --allow was green; all previous phase gates were green at HEAD.

## This run

Four focused commits advanced Phase 5:

- d8442da - refreshed the progress record from code and allowlist.
- ac278b8 - split the MathML renderer, font discovery, metrics and tests into
  four modules; lib.rs is now a 229-line public facade.
- 059a97d - injected the dispatcher as a function pointer into layout handlers,
  removed the MathML tangle allowlist entry, and retargeted the long-file entry
  from lib.rs to render.rs. The deslop ratchet is down to 4 diagnostics.
- 6d04992 - restored MathFont::from_font_datas, dropped accidentally by the
  split; the full workspace build caught the missing public API.

End-of-run gates at HEAD 6d04992, all green:
- `cargo fmt --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`, with `CRE_GOLDEN_EPUB=~/ebooks/3.epub` and
  `CRE_CONSISTENCY_EPUB=~/ebooks/jk.epub`: 32 MathML fixtures, 54 cre-lib unit
  tests and 106 cre-lib integration tests pass; golden page counts and the
  cross-consumer agreement check are unchanged.
- `deslop-please --allow .deslop-please.allow` (4 allowed diagnostics).
- Working tree clean.

## Next step

Split render.rs below 2,000 lines: move the estimates/helpers (roughly
`estimate_*`, `operator_class`, token/fence utilities) into a `measure.rs`
module. This is a mechanical move with no logic change. After that Phase 5
is complete and the next phase is Phase 6 (cre-paint split, including the
shallow cre-pdb module left from Phase 4).

## Blockers

No code blockers. Undecided questions in plan section 9 do not block Phase 5.

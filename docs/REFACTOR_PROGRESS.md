# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run, Phase 5 start).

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
- Phase 7 (completed early with Phase 2). cre-lib/tests has eight entries
  after grouping (3b98b8d).

## Current phase

Phase 5: dissolve the 15-handler MathML tangle. deslop-please still reports
the full clique; the target is a star with `render_node` as the only dispatcher.
File is still 2,919 lines; the < 2,000-line goal remains open as well.

## Baseline at the start of this run

- Working tree clean, HEAD fd88a69.
- .deslop-please.allow: 5 diagnostics (1 MathML tangle, cre-pdb shallow-module,
  three long files: cre-epub 4,227; cre-mathml 2,919; cre-paint 3,830).
- deslop-please --allow is green; all previous phase gates were green at HEAD.

## This run

Review and progress update; first MathML implementation step follows in the
same run. Verification commands and results will be appended here.

## Next step

Convert MathML handlers to return fragments through a renderer context so
only `render_node` dispatches and no `render_*` handler calls a sibling.
Then tighten the allowlist by the tangle entry and split the long file.

## Blockers

No code blockers. Undecided questions in plan section 9 do not block Phase 5.
Phase 5 needs a real rewrite rather than a rename: `render_children` is called
from six handlers and `render_node` from eight, so the recursive descent must be
funnelled through the dispatcher to break the clique.

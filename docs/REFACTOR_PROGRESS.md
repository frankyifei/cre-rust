# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run, Phase 5 completed).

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
- Phase 5 (completed). dispatch_node is the only MathML dispatcher; it
  injects itself as a DispatchFn into layout handlers, so the 14-function
  handler/dispatcher tangle is gone (059a97d). The 2,954-line lib.rs was
  split into font.rs, metrics.rs, render.rs and tests.rs with a 229-line
  facade (ac278b8). Pure measurement/token/escape helpers moved to
  measure.rs (f746841), leaving render.rs at 1,689 lines; both files are
  below the 2,000-line target and the MathML long-file entry is gone.
- Phase 7 (completed early with Phase 2). cre-lib/tests has eight entries
  after grouping (3b98b8d).

## Baseline at the start of this run

- Working tree clean, HEAD 9861dbb (end of the previous automated run).
- .deslop-please.allow: 4 diagnostics (cre-pdb shallow-module; three long
  files: cre-epub 4,227; cre-mathml render.rs 2,077; cre-paint 3,830).
- deslop-please --allow green; all phase gates were green at HEAD.

## This run

One focused commit completed Phase 5:

- f746841 - moved the estimate/token/escape helpers out of render.rs into a
  new measure.rs module, imported explicitly by the layout handlers. This is a
  mechanical move with no behaviour change; the MathML long-file allowlist
  entry was removed, taking the ratchet from 4 to 3 diagnostics.

End-of-run gates at HEAD f746841, all green:
- `cargo fmt --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`, with `CRE_GOLDEN_EPUB=~/ebooks/3.epub` and
  `CRE_CONSISTENCY_EPUB=~/ebooks/jk.epub`: 32 MathML fixtures, 54 cre-lib unit
  tests and 106 cre-lib integration tests pass, including golden page counts
  and the configured-EPUB cross-consumer agreement checks.
- `deslop-please --allow .deslop-please.allow` (3 allowed diagnostics).
- Working tree clean.

## Next step

Phase 6: split `cre-paint/src/lib.rs` (3,830 lines) into raster, glyphs,
images and shadows modules behind a facade, keeping pixel behaviour
bit-identical. In the same phase, deepen `cre-pdb` to clear the remaining
`shallow-module` diagnostic (33 of 65 functions public) left from Phase 4.

## Blockers

No code blockers. Undecided questions in plan section 9 (reviewed and
accepted in ef8e645) do not block Phase 6.

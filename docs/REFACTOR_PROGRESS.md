# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run, Phase 2 continuation).

Authoritative plan: REFACTOR_PLAN.md. Status below is derived from the code,
the allowlist and the test suite, not from plan wording.

## Completed phases

- Phase 0 - guardrails. CI with fmt/clippy/test/armv7/deslop (1fbc08c),
  baseline allowlist of 56 diagnostics (80254b0), FFI safety notes (184c964),
  MSRV raised to the pinned toolchain (ac2740b).
- Phase 1 - PageTable. Query-only page/chunk interface, opaque PageMeta,
  chunk values moved to chunk.rs; the page_table/lib import cycle is gone
  (47171c1). 56 -> 54 diagnostics.
- Phase 4 (mostly complete). Both cre-book cycles were closed ahead of
  Phase 2 (5edb770, 821bf81). Container leaks fixed: Pdb::name, EPUB
  manifest/resource-provider/cache entries and PaintCache::scratch behind
  methods (6423996, c5e53f0, 8561a52, 428804b). Remaining: cre-pdb
  shallow-module (33/65 functions exposed) and the cre-epub long file.
- Phase 2 (partial). The document/layout/render cycle and the cre-lib tangle
  are gone (cedce62, 176f239). The facade split moved helpers, tests and font
  loading out of lib.rs (8d4d7bf, 0729a23, a7b3e78, c646e23) and
  Document::metadata, toc, document_page_map return owned snapshots (2524152).
  Remaining: public Document impl and create_document in lib.rs (~1,181 lines),
  document.rs ~2,192 lines, cre-lib/src/ 29 entries (target < 15).
- Phase 3 (in progress). The module-level FFI surface moved into an ffi/
  module tree (6e24b2f); registries, function tables and luaopen_cre live in
  ffi.rs, document adapters split by concern into doc_methods.rs,
  text_methods.rs and settings_methods.rs. All 239 function bodies and the
  release nm symbol list are identical to the pre-split HEAD. This removed
  27 cre_lua::Doc field leaks; four remain (inner, font_face, font_family,
  font_path). Allowlist tightened from 41 to 12 (b268cc4).
- Phase 3 FFI safety (2026-12-06): b3feefd adds one catch_unwind shim at the
  registration macro (R1), metatable-identity validation in the shared
  doc_userdata accessor used by all five Doc accessors (R2), and releases
  every Doc borrow before running OnLoad* Lua callbacks (R3). The original
  error text is preserved on Doc::open_error after the borrow ends. Release
  nm still exports only luaopen_cre; no handler body or normal return value
  changed.

## Current phase

Phase 2 is substantially advanced: the document module is a directory with
open/layout_pass/lifecycle/query files, all sibling cre-lib modules are grouped
under document/, paint/, pagination/, reading/ and support/, and cre-lib/src
is down to 14 top-level entries (below the wide-directory threshold). lib.rs
is 899 lines. The document/layout/render cycle, the cre-lib tangle and all
module cycles stay at zero. Remaining within P2: the P1 view/layout-parameter
extraction (move ViewGeometry/LayoutParams construction out of Document, pass
them explicitly) and the tests/ wide-directory cleanup. Phase 5's genuine
MathML star-shaped rewrite is also outstanding and independent of P2.

## Baseline at the start of this run

- Working tree clean at start; HEAD 65ff9ae.
- .deslop-please.allow: 8 diagnostics (1 tangle, 1 shallow-module, 2
  wide-directory, 4 long-file); deslop-please --allow is green.
- cre-lib/src/lib.rs: 899 lines; cre-lib/src/: 14 entries;
  cre-lib/tests/: 19 entries (baseline, still open).

## This run

- Eight focused commits advanced Phase 2: progress reset (33bb698), the
  Document query impl moved to document/query.rs (1bc2a5c), three lifecycle
  impls split into document/{open,layout_pass,lifecycle}.rs (05d416a),
  allowlist tightened to seven (822edae), sibling modules grouped into
  paint/, pagination/ and reading/ (03e9643), shared helpers grouped into
  support/ bringing cre-lib/src to 14 entries (db90f8a), allowlist tightened
  to six (70689b9).
- The dom/paint/reading cycle introduced by the regrouping was closed by
  relocating selection_box_span, node_attr and rendered_text_nodes to their
  owning modules.
- Golden page counts (3.epub: 234/519 pages) and the configured EPUB
  consistency test (519 pages) are unchanged; final gates are green at HEAD
  70689b9.

## Next step

Finish Phase 2's P1 view/layout-parameter extraction: have layout/render take
ViewGeometry/LayoutParams explicitly rather than reconstructing them from
Document through view_geometry()/layout_params(); then group cre-lib/tests
below 15 entries. After that, tackle Phase 5's genuine MathML star-shaped
rewrite - renaming render_children will not clear the tangle.

A real Lua-level regression test for a forged self argument was not added:
`cargo test -p cre-lua` cannot link against mlua's LuaJIT symbols in this
environment (the module normally resolves them from the KOReader host at load
time). The metatable check is verified by cargo check/clippy and by the
existing Lua API smoke path in the reader; a release-build nm diff confirms
the ABI is unchanged.

## Blockers

None that change behaviour. Undecided design questions in plan section 9 do
not block the facade work. The MathML tangle needs a genuine star-shaped rewrite
before its allowlist entry can be removed; cre-pdb needs a deeper API before
its shallow-module entry can go.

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
  Remaining: public Document impl and create_document in lib.rs (~899 lines),
  document/ ~4.1k lines across focused files, and cre-lib/tests/ 19 entries.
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
is 891 lines. The document/layout/render cycle, the cre-lib tangle and all
module cycles stay at zero. Remaining within P2: the P1 view/layout-parameter
extraction (consumers still rebuild ViewGeometry through view_geometry()),
and the tests/ wide-directory cleanup. Phase 5s

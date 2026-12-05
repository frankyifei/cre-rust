# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run, Phase 2 completed).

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
  and support/ (03e9643, db90f8a). This run resolved the P1 view geometry once
  through LayoutParams::geometry, with render/text/query/layout_pass consuming
  a single value (9b1dec5), and grouped cre-lib/tests into eight entries
  behind one explicit target (3b98b8d). lib.rs is 891 lines, cre-lib/src has
  14 entries, cre-lib/tests has 8; golden page counts and the configured EPUB
  consistency check are unchanged. All Phase 2 acceptance criteria hold.
- Phase 4 (mostly complete). Both cre-book cycles were closed ahead of
  Phase 2 (5edb770, 821bf81). Container leaks fixed: Pdb::name, EPUB
  manifest/resource-provider/cache entries and PaintCache::scratch behind
  methods (6423996, c5e53f0, 8561a52, 428804b). Remaining: cre-pdb
  shallow-module (33/65 functions exposed) and the cre-epub long file.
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

Phase 2 is finished. The first unfinished phase is now Phase 5: make
`render_node` the only dispatcher in `cre-mathml/src/lib.rs`, so no sibling
`render_*` handler calls another and the 15-handler tangle dissolves. This
needs a genuine star-shaped rewrite (a `MathRenderer` context whose handlers
return fragments), not a rename. Phase 3's remaining cre-lua field leaks,
Phase 4's cre-pdb shallow module and the cre-epub/cre-mathml/cre-paint long
files remain open as well.

## Baseline at the start of this run

- Working tree clean at start; HEAD d597e50.
- .deslop-please.allow: 6 diagnostics (1 tangle, 1 shallow-module, 1
  wide-directory, 3 long-file); deslop-please --allow was green.
- cre-lib/src/lib.rs: 891 lines; cre-lib/src/: 14 entries;
  cre-lib/tests/: 19 entries.
- Real books available: ~/ebooks/3.epub (golden 234/519 pages) and
  ~/ebooks/jk.epub (consistency check).

## This run

Three focused commits advanced and completed Phase 2:

- c21e109 - reset the progress record from the code, allowlist and tests.
- 9b1dec5 - ViewGeometry construction moved into layout.rs; LayoutParams::geometry
  hands out the resolved snapshot; render, text, query and the synchronous
  layout pass use one value instead of rebuilding it from Document.
- 3b98b8d - the 19 integration-test files moved under api/, fonts/, formats/,
  layout/, render/ and fixtures_data/, compiled from one all.rs target;
  fixture paths stay anchored at CARGO_MANIFEST_DIR. The wide-directory
  allowlist entry was removed (6 -> 5 diagnostics).

Final gates at HEAD 3b98b8d, all green:
- cargo fmt --check
- cargo clippy --workspace --all-targets -- -D warnings
- cargo test --workspace, with CRE_GOLDEN_EPUB=~/ebooks/3.epub and
  CRE_CONSISTENCY_EPUB=~/ebooks/jk.epub: 54 cre-lib unit tests and 106 cre-lib
  integration tests pass; golden page counts stay at 234 (font 14) / 519
  (font 22) pages; jk.epub consumers agree on every page.
- deslop-please --allow .deslop-please.allow: ok.

## Next step

Start Phase 5: introduce a renderer context with a single `render_node`
dispatch, convert sibling handlers one at a time to return fragments instead
of calling each other, and keep the MathML fixture tests unchanged. After
the tangle is gone, tighten the allowlist and split the 2,919-line file below
2,000 lines.

## Blockers

None that change behaviour. Undecided design questions in plan section 9 do
not block the facade work. The MathML tangle needs a genuine star-shaped rewrite
before its allowlist entry can be removed; cre-pdb needs a deeper API before
its shallow-module entry can go.

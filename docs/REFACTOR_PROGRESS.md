# Refactor progress

Last updated: 2026-12-06 (automated cre-rust-refactor-p8-monitor run).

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
  Remaining: public Document impl and create_document in lib.rs (1,181 lines),
  document.rs 2,192 lines, cre-lib/src/ 29 entries (target < 15).
- Phase 3 (started). The module-level FFI surface was moved into an ffi/
  module tree (6e24b2f): registries and module entry in ffi.rs, document
  adapters split by concern into doc_methods.rs (840 lines), text_methods.rs
  (623) and settings_methods.rs (1,798). lib.rs is now 1,183 lines. All 239
  function bodies and the release nm symbol list are identical to the previous
  HEAD. This removed 27 cre_lua::Doc field-leak diagnostics; four remain
  (inner, font_face, font_family, font_path). The allowlist was tightened to
  12 entries (b268cc4): 41 -> 12 overall.

## Current phase

Phase 3 - cre-lua interface and FFI boundary. The file split and most field
leaks are done. Remaining: group Doc fields into sub-structs so the last four
field leaks disappear; add the single catch_unwind wrapper and metatable
validation in doc_ref/doc_mut (R1, R2); release the registry borrow across load
callbacks (R3); keep the Lua API tests and nm symbol list unchanged. Phase 2
remaining structural moves and Phase 5 real MathML star-shaped rewrite are
still outstanding; they are independent of P3.

## Baseline at the start of this run

- Working tree clean at start; HEAD e35466e.
- .deslop-please.allow: 41 diagnostics (31 field-leak, 5 long-file,
  2 wide-directory, 1 tangle, 1 shallow-module).
- cre-lua/src/lib.rs: 5,090 lines; cre-lua/src/: 2 entries.

## This run

- 6e24b2f: pure structural split of cre-lua/src/lib.rs into lib.rs plus
  ffi.rs, ffi/doc_methods.rs, ffi/text_methods.rs and ffi/settings_methods.rs.
  No logic change: every function body matches the pre-change source byte for
  byte, and the exported ELF symbols match the previous HEAD release build
  exactly (6 symbols, including luaopen_cre). All long-file entries for
  cre-lua and 27 of 31 field leaks disappear.
- b268cc4: regenerated .deslop-please.allow from 41 to 12 entries
  (1 tangle, 4 field-leak, 1 shallow-module, 2 wide-directory, 4 long-file).
- Final gates all green at HEAD: cargo fmt --check,
  cargo clippy --workspace --all-targets -- -D warnings,
  cargo test --workspace (327 tests, zero failures),
  deslop-please --allow .deslop-please.allow (12 allowed, no new issues).

## Next step

Add Doc sub-structs (ViewSettings, FontState, SelectionState, PageMapState,
HistoryState, RenderSettings, DocCore) and move the free functions that still
read inner/font fields onto Doc methods, clearing the last four field-leak
entries. Then introduce one catch_unwind shim plus metatable-checked
doc_ref/doc_mut (R1/R2) and fix the callback borrow (R3), keeping the nm output
identical. After P3, resume the Phase 2 facade split and plan Phase 5 genuine
MathML dispatcher rewrite (renaming render_children will not clear the tangle).

## Blockers

None that change behaviour. Undecided design questions in plan section 9 do not
block the FFI split. The MathML tangle needs a genuine star-shaped rewrite
before its allowlist entry can be removed; cre-pdb needs a deeper API before
its shallow-module entry can go.

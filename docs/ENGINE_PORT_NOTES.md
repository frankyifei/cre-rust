# Engine-port notes

Decisions taken where the plan was silent or conflicted with the code as it
actually is, plus the tracked leaks. Phase 0 findings first.

## Harness and baseline choices

- **Golden harness location.** The plan suggests `tests/golden/` or an example.
  Both use only the public API, and the blitz-only block needs the internal line
  table (`block`, `offset`, `page`, node id), which is crate-private. The
  harness therefore lives in `crates/cre-lib/src/testing/golden` behind
  `#[cfg(test)]`; it adds nothing to the product, and the JSONL files stay under
  `tests/golden/` as the plan asks.
- **Golden profile.** Generated and verified with `cargo test --release`. Juliet
  alone took >5 minutes in debug; the whole corpus takes 43 s in release and the
  three-run self-check 130 s. Debug and release goldens are never mixed.
- **Corpus and fonts are external.** The repository does not carry the 8+
  books the plan assumes (only Juliet, Leaves, Links, sample FB2/MD/TXT are
  committed), and it has no `tests/fonts` directory. Instead:
  `CRE_GOLDEN_CORPUS` points at a directory holding the private books (CJK,
  vertical text, SVG spine, MOBI, KF8, large); missing books are skipped, so
  CI still runs the committed part. `CRE_GOLDEN_FONT` and
  `CRE_GOLDEN_FALLBACK_FONTS` pin the faces (default DejaVu Serif plus the
  installed CJK fallbacks); `system_fonts` was already off, so the golden files
  do not depend on font discovery. Private books store every text and TOC title
  as a digest, never an excerpt.
- **Settings and sampling.** All five settings entries run for every book;
  books marked `large` also get a lazy-open run after the background worker has
  fully drained. Interaction samples run on every page up to 100 pages and on
  the bitmap sample set beyond that; bitmaps cover first/last pages, six
  fixed-seed picks and up to six chunk starts. These caps keep the gate under a
  minute; they are properties of the harness, not of the product.
- **Metrics are product coupling only.** `src/testing/` (golden master,
  benchmarks, consistency guard) is excluded from `engine_seam_metrics.sh`.
  The plan's "xpointer.rs about 107 NodeId" was an import-line estimate; the
  measured total is 89 occurrences on product files. A non-product test file
  moving must not move the ratchet.
- **deslop wide-directory.** Adding the harness and benchmarks pushed
  `cre-lib/src` to 17 root entries (limit 15). C8 forbids allow entries, so the
  test-only modules moved under one `src/testing/` tree; the root is back to 15
  and the product build is unchanged.
- **Release profile (D4).** Recorded, not changed: device builds use `LTO=thin`,
  `codegen-units=1` and per-preset `RUSTFLAGS` CPU flags; `Cargo.toml` keeps
  `panic = "unwind"` and default `opt-level`.

## Tracked leaks (D1)

- `FontHandle = Arc<FontContext>` will be the one engine type crossing the
  `LayoutEngine` port in Phase 5. Not introduced yet.
- D1 allowlist for font symbols: `lib.rs`, `layout.rs`, `document/mod.rs`,
  `paint/ink.rs`, `support/font_support.rs`. No file outside the list names a
  fontique type. Remove the allowlist when the font work is picked up.
- Parley stays a named dependency of the `engine` module (D1); Phase 4's
  `TextQuery` implementation lives inside `engine/blitz/` where naming parley is
  allowed. Accepted scope assumption.

## Deferred (D2)

No crate split. Phase 7 stays out of scope; the Blitz adapter lives in
`cre-lib/src/engine/`.

## Phase 1 findings

(empty; filled in as the NodeKey migration starts)

## Problems needing a human decision

None.

# Engine-port notes

Decisions taken where the plan was silent or conflicted with the code as it
actually is, plus the tracked leaks.

## Phase 0 — harness and baseline choices

- **Golden harness location.** The plan suggests `tests/golden/` or an example.
  Both use only the public API, and the blitz-only block needs the internal line
  table (`block`, `offset`, `page`, node id), which is crate-private. The
  harness therefore lives in `crates/cre-lib/src/testing/golden` behind
  `#[cfg(test)]`; the JSONL files stay under `tests/golden/`.
- **Golden profile.** Generated and verified with `cargo test --release`
  (debug is >5 minutes for Juliet alone); the two profiles are never mixed.
- **Corpus and fonts are external.** `CRE_GOLDEN_CORPUS` points at a directory
  with the private books (CJK, vertical, SVG spine, MOBI, KF8, large); missing
  books are skipped. `CRE_GOLDEN_FONT` / `CRE_GOLDEN_FALLBACK_FONTS` pin the
  faces; system font discovery was already off. Private books store text and
  TOC titles as digests only and are never copied into the repository.
- **Settings and sampling.** All five settings entries run for every book;
  `large` books add a lazy-open run after the worker drains. Interaction
  samples cover every page up to 100, then the bitmap sample set; bitmaps cover
  first/last pages, six fixed-seed picks and up to six chunk starts.
- **Metrics are product coupling only.** `src/testing/` is excluded from
  `engine_seam_metrics.sh`; the plan's "xpointer.rs about 107 NodeId" was an
  import-line estimate, the measured product total was 89.
- **deslop wide-directory.** Adding the harness pushed `cre-lib/src` to 17
  entries (limit 15). C8 forbids allow entries, so the test-only modules moved
  under one `src/testing/` tree.
- **Release profile (D4).** Recorded, not changed: device builds use `LTO=thin`,
  `codegen-units=1` and per-preset `RUSTFLAGS`; `Cargo.toml` keeps
  `panic = "unwind"` and the default `opt-level`.

## Phase 1 — `NodeKey` findings

- **Where `NodeKey` and `Tag` live.** The plan places `NodeKey` in
  `cre-lib/src/model/ids.rs`. A new root module would take `cre-lib/src` from
  15 to 16 entries and fail the deslop wide-directory gate, and putting the
  types in `support` makes `engine` depend on `support` while `support` already
  depends on `engine` (support → style → mathml → engine), which deslop reports
  as a module cycle. Both types therefore live in `engine/ids.rs` and
  `engine/tags.rs`, next to their only conversions, which is the one placement
  with no back-edge. They remain neutral (no engine type names except the
  conversions); the deferred crate split (D2) moves them to the api crate.
- **Ordering.** `NodeId` orders by slot index (low 32 bits) then version (high
  32 bits), not by the raw `u64`. `NodeKey` implements the same order by hand
  so line-table sorting is unchanged; a test inside `engine/ids.rs` compares it
  against `NodeId` for every combination of the interesting raw values.
- **Conversion sites.** `from_engine`/`into_engine` live only in
  `engine/ids.rs`; call sites at Blitz touch points are temporary and are the
  Phase 2 work list: **N0 = 22 `into_engine`, 20 `from_engine`**.
- **Tag comparisons.** `Tag` lists only what is compared today (the replaced
  set, `span`, `style`, `a`). Attribute-name comparisons (`class`, `style`,
  `href`, `data-*`) are attribute lookups, not tags, and stay until the
  attribute port. `Point` stays the engine type through Phase 5, as the plan
  says; its numeric fields are untouched.
- **`NodeId` persistence.** Confirmed absent from `cre-lua`, absent from any
  serialization, and absent from XPointer strings (structural paths only). The
  golden `blitz_only` line-table digest hashes raw key bytes, so it matches the
  Phase 0 files and proves the stored values did not move.
- **C4 assertion.** `LineEntry` is compile-time pinned to 24 B on 64-bit and
  16 B on 32-bit in `pagination/chunk.rs`; `NodeKey` is pinned in size and
  alignment against `NodeId` in `engine/ids.rs`.

## Measurement method

G5 micro-benchmarks are small enough that WSL2 machine load moves them by a few
percent between sessions. At the end of a phase, if a median moves more than the
allowed band, the phase-end check is an interleaved A/B against a worktree at
the phase's start commit in the same time window (Phase 1: `hit_test` 4.57 vs
4.60 µs, `word_at` 10.36 vs 10.49 µs, current vs baseline — no regression).
Absolute numbers are only compared on this machine.

## Tracked leaks (D1)

- `FontHandle = Arc<FontContext>` will be the one engine type crossing the
  `LayoutEngine` port in Phase 5. Not introduced yet.
- D1 allowlist for font symbols: `lib.rs`, `layout.rs`, `document/mod.rs`,
  `paint/ink.rs`, `support/font_support.rs`. 0 outside the list.
- Parley stays a named dependency of the `engine` module (D1); Phase 4's
  `TextQuery` lives inside `engine/` where naming parley is allowed.

## Deferred (D2)

No crate split. Phase 7 stays out of scope; the Blitz adapter lives in
`cre-lib/src/engine/`.

## Problems needing a human decision

None.

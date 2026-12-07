# Engine-port notes

Decisions taken where the plan was silent or conflicted with the code as it
actually is, plus the tracked leaks.

## Phase 0 — harness and baseline choices

- **Golden harness location.** The plan suggests `tests/golden/` or an example;
  the blitz-only line-table digest needs crate-private access, so the harness
  lives in `crates/cre-lib/src/testing/golden` behind `#[cfg(test)]` while the
  JSONL files stay under `tests/golden/`.
- **Golden profile.** Verified with `cargo test --release`; debug is >5 minutes
  for Juliet alone, and profiles are never mixed.
- **Corpus and fonts are external.** `CRE_GOLDEN_CORPUS` points at a directory
  with the private books; missing books are skipped. `CRE_GOLDEN_FONT` /
  `CRE_GOLDEN_FALLBACK_FONTS` pin the faces. Private books store text and TOC
  titles as digests only and never enter the repository.
- **Metrics are product coupling only**; `src/testing/` is excluded from the
  ratchet. The deslop wide-directory limit (15 entries) drove the single
  `src/testing/` tree.
- **Release profile (D4)** recorded, not changed: device builds use LTO thin,
  codegen-units 1 and per-preset RUSTFLAGS.

## Phase 1 — `NodeKey` findings

- **Where `NodeKey` and `Tag` live.** A new `model/` module breaks the deslop
  wide-directory gate, and `support` would create an engine↔support module
  cycle, so both live in `engine/ids.rs` and `engine/tags.rs` beside their only
  conversions. They stay neutral; D2's crate split moves them later.
- **Ordering** mirrors `NodeId` (slot index, then version) by hand; a test in
  `engine/ids.rs` compares it against `NodeId` for every interesting raw value.
- **Conversions** live only in `engine/ids.rs`. Phase 1 ended with N0 = 22
  `into_engine` / 20 `from_engine` call sites.
- **Tag comparisons** go through `element_is_tag` with atom compares; attribute
  names are string compares (data-* names are not in the atom macro).
- **`NodeId` persistence** confirmed absent from Lua, from serialization and
  from XPointer strings. The golden blitz-only digest hashes raw key bytes.
- **C4 assertions** pin `NodeKey` size/alignment against `NodeId` and the line
  entry at 24 B / 16 B.

## Phase 2 — `DomRead` findings

- **Port shape.** `DomRead::Node<'a>` is a GAT returning a `Copy` handle;
  `children()` returns `impl Iterator`, so the traits are intentionally not
  dyn-compatible. Methods were added per migrated caller only.
- **Layout-order children.** The engine stores them in a `ThinVec`, which the
  crate does not depend on, so an owning iterator would leak that type.
  `layout_children_len()` + `layout_child(index)` borrow the `RefCell` per call
  instead (no allocation, still O(children)).
- **Selectors.** `page_breaks` stores `SelectorHandle` values parsed once per
  rule; the adapter matches them with the engine's raw matcher. `BaseDocument`
  is no longer exported from `engine/`.
- **Attributes.** `AttrName` covers the names actually read. `data-*` names
  cannot use `local_name!` (not in the static atom set), so the adapter
  compares strings exactly as the old `node_attr` did.
- **Inline layout leak.** `DomNode::text_layout()` returns parley's
  `TextLayout`; only `xpointer.rs` uses it, to build `LayoutTextMap` and read a
  block's layout text. Phase 3's `InlineRead` replaces it with neutral
  `inline_text` / `line` accessors, which removes the last `TextLayout` names
  outside `engine/`. Tracked here as the next engine type to move.
- **Temporary conversions left.** `document/query.rs` converts through
  `common_ancestor` (a `text.rs` helper that moves in Phase 4); everything else
  passes keys or handles. Remaining counts: 13 `into_engine`, 9 `from_engine`.
- **Exit criterion nuance.** `\bNode\b` also matches the port's own `D::Node`
  associated type; engine `Node` references in the six target files are zero.
  `document/mod.rs` reached zero through the document-level helpers rather than
  its own step, since its only direct DOM use was `collect_anchor_maps` and the
  page lookups.

## Measurement method

G5 micro-benchmarks are small enough that WSL2 load moves them by a few percent
between sessions. At a phase end, if a median moves outside the band, the
check is an interleaved A/B against a worktree at the phase-start commit in the
same time window. Phase 1: hit_test 4.57 vs 4.60, word_at 10.36 vs 10.49.
Phase 2: render 48.4 vs 49.2 ms, hit_test 4.37 vs 4.65, word_at ~9.1 vs ~10.6 —
no regressions; the isolated +6 % render reading was load.

## Tracked leaks (D1)

- `FontHandle = Arc<FontContext>` will cross the `LayoutEngine` port in Phase 5.
- D1 font allowlist: `lib.rs`, `layout.rs`, `document/mod.rs`, `paint/ink.rs`,
  `support/font_support.rs`. 0 outside the list.
- Parley remains a named dependency of `engine/`; Phase 4's `TextQuery` lives
  inside it.
- `DomNode::text_layout()` (parley `TextLayout`) — removed by Phase 3.

## Deferred (D2)

No crate split. Phase 7 stays out of scope; the Blitz adapter lives in
`cre-lib/src/engine/`.

## Problems needing a human decision

None.

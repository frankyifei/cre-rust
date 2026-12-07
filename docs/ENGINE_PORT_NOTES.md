# Engine-port notes

Decisions taken where the plan was silent or conflicted with the code as it
actually is, plus the tracked leaks.

## Phase 0 — harness and baseline choices

- **Golden harness location.** `src/testing/golden` behind `#[cfg(test)]`
  (the line-table digest needs crate-private access); JSONL files under
  `tests/golden/`.
- **Golden profile.** `cargo test --release`; profiles never mixed.
- **Corpus and fonts are external.** `CRE_GOLDEN_CORPUS` /
  `CRE_GOLDEN_FONT` / `CRE_GOLDEN_FALLBACK_FONTS`; missing books skip; private
  books store text as digests only.
- **Metrics are product coupling only** (`src/testing/` excluded). deslop's
  wide-directory limit produced the single `src/testing/` tree.
- **Release profile (D4)** recorded, not changed.

## Phase 1 — `NodeKey` findings

- `NodeKey`/`Tag` live in `engine/ids.rs` and `engine/tags.rs` (a new
  `model/` breaks deslop's wide-directory gate; `support` would close a module
  cycle). Ordering mirrors `NodeId` by hand and is tested against it.
- Conversions live only in `engine/ids.rs`; Phase 1 ended at N0 = 22/20.
- Tags compare through atoms; attributes compare as strings (`data-*` names
  are not in the atom macro).
- `NodeId` never reaches disk, Lua or XPointers. C4 size assertions added.

## Phase 2 — `DomRead` findings

- **Port shape.** GAT handle, `Copy`; `children()` returns `impl Iterator`
  (not dyn-compatible by design). Methods added per migrated caller.
- **Layout-order children.** Engine stores them in a `ThinVec` (not a crate
  dependency), so `layout_children_len()` + `layout_child(index)` borrow the
  `RefCell` per call instead of leaking an owning iterator.
- **Selectors.** `SelectorHandle` parsed once per rule; `BaseDocument` is no
  longer exported.
- **Attributes.** `AttrName` covers used names; string compare as before.
- **Temporary conversions left.** `document/query.rs` goes through the
  `common_ancestor` helper (text.rs, Phase 4). 13 `into_engine`, 9
  `from_engine`.
- **Exit criterion nuance.** `\bNode\b` also matches the port's own `D::Node`;
  engine `Node` usage in the six target files is zero.

## Phase 3 — `InlineRead` findings

- **Callback, not iterator.** A lazy DFS iterator over the engine's
  `layout_children` `RefCell<ThinVec<_>>` would have to own borrow guards and
  could not name the `ThinVec` type; `for_each_inline_line(&mut impl
  FnMut(InlineLine))` is lazy, allocation-free and keeps the adapter's
  traversal detail internal. The upper layer's only storage stays the
  `Vec<LineBox>` the old code built.
- **Per-run alignment in the adapter.** `TextPiece` carries the source
  position of every character because the run-cursor alignment replays engine
  text nodes; `LayoutTextMap::new` is then a neutral builder over pieces and
  `inline_text(block)`. The alignment Vec per run already existed.
- **Ink metrics moved.** `font_ink`/`glyph_bounds` moved from paint to
  `engine/ink.rs` (pure move): the adapter needs them, and engine → paint
  would have closed a module cycle (paint already uses the engine). The D1
  allowlist loses `paint/ink.rs`.
- **Removed leak.** `DomNode::text_layout()` and the engine's `TextLayout`
  re-export are gone. Remaining inline-layout readers are text.rs's hit / word
  / selection paths, which are Phase 4's `TextQuery` by design.
- **New read.** `source_element_at(block, byte)` replaces the cluster scan in
  `source_element_at_line_offset` so link hit-testing no longer walks runs
  itself.

## Measurement method

G5 micro-benchmarks move by a few percent with WSL2 load; at a phase end, an
out-of-band median is re-checked with an interleaved A/B against a worktree at
the phase-start commit in the same time window. Phases 1–3 found no
regressions (Phase 3: line collection 5.1 vs 5.4 ms/chunk, render 53.2 vs
57.0 ms, hit_test 4.25 vs 4.54, word_at 9.08 vs 10.18).

## Tracked leaks (D1)

- `FontHandle = Arc<FontContext>` crosses the `LayoutEngine` port in Phase 5.
- D1 font allowlist: `lib.rs`, `layout.rs`, `document/mod.rs`,
  `support/font_support.rs` (`paint/ink.rs` moved into `engine/`). 0 outside.
- Parley stays a named dependency of `engine/`; Phase 4's `TextQuery` lives
  inside it.

## Deferred (D2)

No crate split. Phase 7 stays out of scope; the Blitz adapter lives in
`cre-lib/src/engine/`.

## Problems needing a human decision

None.

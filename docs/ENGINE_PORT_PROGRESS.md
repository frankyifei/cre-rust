# Engine-port progress

Reference: `cre-rust_Rendering_Engine_Replaceability_Implementation_Plan_(English).md`.
One entry per plan step. Gate results are recorded with their measured values.

## Phase 0 — safety net (done)

Commits (in order, on top of `0abacc8`):

| commit | what |
| --- | --- |
| `1e2307f` | the plan itself |
| `99b5fca` | `scripts/engine_seam_metrics.sh` + starting numbers |
| `76346bf` | golden master harness, goldens, MathML fixture, `scripts/engine_golden.sh` |
| `808bd18` | micro-benchmarks, `scripts/engine_baseline.sh`, `docs/ENGINE_BASELINE.md` |
| `b1bda55` | test-only harness moved under `src/testing` (deslop wide-directory) |

Gate results at the end of Phase 0:

- G1: `cargo fmt --check` clean; `cargo clippy --workspace --all-targets -D warnings` clean.
- G2: `cargo test --workspace` — 329 passed, 0 failed, 6 ignored.
- G3: `scripts/engine_golden.sh` verifies byte-for-byte with the private corpus
  (50 s) and with the repository corpus only (14 s); three generations identical.
- G4: armv7 `cargo check` clean; `deslop-please` reports `ok`.
- G5 / G6 / G7: recorded in `docs/ENGINE_BASELINE.md`.

## Phase 1 — engine-neutral `NodeKey` (done)

| commit | what |
| --- | --- |
| `eea3af3` | `NodeKey` + line boxes (N0 conversions recorded) |
| `68a8a87` | `ActiveChunk` image / rendered-text sets |
| `e3878a8` | `LayoutTextMap` / `TextMapCache` keys |
| `8a5061f` | TOC anchors |
| `fe32111` | line-table `BlockId` |
| `b4b3fd4` | neutral `Tag` enum; `NodeKey`/`Tag` moved into `engine/` |
| `2245f5f` | C4 line-entry size assertion |
| `ffc19f3` | baseline-script filter fix after the module move |

What changed: `LineBox.node_id`/`source_element_id`, `ActiveChunk`'s
`image_nodes`/`rendered_text_nodes`, the text-map caches, the TOC anchor map and
the line table all store `NodeKey`. Tag comparisons (`img`, `svg`, `video`,
`canvas`, `object`, `embed`, `span`, `style`, `a`) go through
`element_is_tag` with an atom comparison. Conversions live only in
`engine/ids.rs`.

`NodeId` is confirmed not to reach disk or Lua: no `NodeId` in `cre-lua`, no
serde on the page index, and XPointers are structural paths (tag names and
child indices), never ids. The golden line-table digest hashes the raw key
bytes, which is why it still matches the Phase 0 files.

### Phase 1 gates

- G1: fmt and `clippy --workspace --all-targets -D warnings` clean.
- G2: 330 passed, 0 failed, 6 ignored.
- G3: golden master byte-for-byte identical, with and without the private corpus.
- G4: armv7 `cargo check` clean; `deslop-please` `ok`.
- G5 (phase end): open+layout median 236.4 ms (baseline 247.7), line collection
  5.2 ms/chunk (5.4), peak RSS 81.4 MB (83.3), accounted bytes **exactly
  equal**. Micro-benchmarks: an interleaved same-window A/B against a worktree
  at the Phase 0 product code measured `hit_test` p50 4.57 vs 4.60 µs and
  `word_at` 10.36 vs 10.49 µs (current vs baseline), so the earlier +3–5 %
  reading was machine drift, not a regression. `render_page` median 51.6 ms
  (57.0 baseline).
- G6 (phase end): rebuilt `libkoreader-cre.so` is 21 182 340 B (delta 0) and the
  exported symbol list is unchanged (same SHA-256).
- G7 (ratchet): `NodeId` 89 → 62, `Node` stays 75, `HtmlDocument` stays 36,
  `into_engine` 22 / `from_engine` 20 (N0 = 22) — the Phase 2 work list. D1
  font allowlist unchanged, 0 violations.

## Phase 2 — read-only DOM port (`DomRead`) (next)

Work list: the 22 `into_engine` sites (and 20 `from_engine` sites) plus the
DOM-walking code the plan lists, in this order: `dom.rs`,
`paint/page_boxes.rs`, `pagination/page_breaks.rs`, `document/mod.rs`,
`reading/navigate.rs`, then the DOM-walking half of `reading/xpointer.rs`
(`LayoutTextMap` already moved; the path/resolve helpers are left for Phase 3).
Design is the GAT handle (`DomNode<'a>` + `DomRead::node/root`), statically
dispatched, one implementation, no `dyn`, no new allocations.

## Blocked / open

Nothing is waiting on a human. The D1 scope assumption (Phase 4 proceeds with
the Blitz `TextQuery` implementation inside the engine module) is accepted; the
D1 font leak and the D2 crate split stay deferred as the plan decided.

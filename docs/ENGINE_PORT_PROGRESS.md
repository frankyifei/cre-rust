# Engine-port progress

Reference: `cre-rust_Rendering_Engine_Replaceability_Implementation_Plan_(English).md`.
One entry per plan step. Gate results are recorded with their measured values.

## Phase 0 — safety net (done)

| commit | what |
| --- | --- |
| `1e2307f` | the plan itself |
| `99b5fca` | `scripts/engine_seam_metrics.sh` + starting numbers |
| `76346bf` | golden master harness, goldens, MathML fixture, `scripts/engine_golden.sh` |
| `808bd18` | micro-benchmarks, `scripts/engine_baseline.sh`, `docs/ENGINE_BASELINE.md` |
| `b1bda55` | test-only harness moved under `src/testing` (deslop wide-directory) |

Phase 0 gates: fmt/clippy clean; 329 tests; golden identical with and without
the private corpus and stable over three generations; armv7 check; deslop `ok`;
baselines in `docs/ENGINE_BASELINE.md` (open+layout 247.7 ms, render p50
57.0 ms, hit_test 4.54 us, word_at 10.18 us, RSS 83.3 MB, .so 21 182 340 B).

## Phase 1 — engine-neutral `NodeKey` (done)

Commits `eea3af3`, `68a8a87`, `e3878a8`, `8a5061f`, `fe32111`, `b4b3fd4`
(`Tag`), `2245f5f` (C4 assertion), `ffc19f3` (script fix). LineBox,
ActiveChunk sets, text-map caches, TOC anchors and the line table store
`NodeKey`; tag comparisons go through `element_is_tag`. Golden identical, 330
tests, .so delta 0, NodeId 89 → 62, N0 = 22/20 conversions.

## Phase 2 — read-only DOM port (`DomRead`) (done)

Commits `75ecbd8` (port + dom.rs), `7bfb00c` (page_boxes), `f41f92e`
(page_breaks), `7c1d8d1` (navigate), `2b582ad` (xpointer). Six target files
read the DOM only through `DomRead`/`DomNode`; no engine `Node` /
`element_data` / `text_data` remains (only the port's `D::Node` associated
type). Golden identical at every step, 330 tests, armv7 .so −4 KiB with the
same symbols. Phase-end G5 A/B: render 48.4 vs 49.2 ms, hit_test 4.37 vs
4.65 us, word_at ~9.1 vs ~10.6 us. Metrics: NodeId 11, Node 14, into_engine
13, from_engine 9.

## Phase 3 — read-only inline-layout port (`InlineRead`) (done)

| commit | what |
| --- | --- |
| `36fb664` | font ink metrics moved into `engine/ink.rs` (no logic change) |
| `c942271` | `InlineRead` + `InlineLine`/`TextPiece`, geometry and map split |

`engine/inline.rs` reads parley's `TextLayout` (lines, glyph runs, clusters,
inline-box ids) and yields neutral `InlineLine` values (text range, box and ink
geometry, selection reference, source element, placeholder flag) through a
lazy callback, plus `TextPiece` per styled run and `source_element_at(block,
byte)`. `geometry.rs` only builds `LineBox` and runs the formula ordering pass;
`LayoutTextMap::new` is now the neutral map builder over pieces + inline text,
and every map consumer takes `D: InlineRead`. `DomNode::text_layout` and the
engine's `TextLayout` re-export are gone.

### Phase 3 gates

- G1: fmt and `clippy --workspace --all-targets -D warnings` clean.
- G2: 330 passed, 0 failed, 6 ignored.
- G3: golden master byte-for-byte identical (line-table digest included).
- G4: armv7 `cargo check` clean; `deslop-please` `ok`.
- G5 (phase end): line collection 5.1 ms/chunk (5.4 baseline, the red line),
  open+layout 239.0 ms (247.7), render 53.2 ms (57.0), hit_test 4.25 us
  (4.54), word_at 9.08 us (10.18), RSS 82.2 MB, accounted bytes exactly equal.
- G6 (phase end): `.so` 21 178 244 B (same as Phase 2, −4 KiB vs baseline),
  same exported symbol list.
- G7: TextLayout 2 → 0, PositionedLayoutItem 3 → 1, Node 14 → 9; NodeId 10;
  into_engine 13, from_engine 11.

## Phase 4 — text interaction port (`TextQuery`) (next)

Remaining inline-layout readers are `reading/text.rs` hit/word/selection
(lines 74/181/497/540) — exactly Phase 4's scope. Per the plan: first take a
denser interaction sampling (5 points per line plus every word boundary),
regenerate and commit the goldens, classify every text.rs function in
`docs/ENGINE_PORT_NOTES.md`, then move one function per commit (pure move, then
optional neutralization) into `engine/blitz/text_query.rs` behind the
`TextQuery` trait, on its own branch.

## Blocked / open

Nothing is waiting on a human. D1/D2 deferrals unchanged.

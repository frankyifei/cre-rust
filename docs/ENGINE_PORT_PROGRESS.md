# Engine-port progress

Reference: `cre-rust_Rendering_Engine_Replaceability_Implementation_Plan_(English).md`.
One entry per plan step. Gate results are recorded with their measured values.

## Phase 0 — safety net (done, main)

Commits `1e2307f`, `99b5fca`, `76346bf`, `808bd18`, `b1bda55`. Golden master
(31 books, 157 settings entries), determinism ×3, baseline script and
`docs/ENGINE_BASELINE.md`, seam metrics. Gates: 329 tests, deslop ok, baselines
recorded (open+layout 247.7 ms, render 57.0 ms, hit_test 4.54 us, word_at
10.18 us, .so 21 182 340 B / 7 symbols).

## Phase 1 — `NodeKey` (done, main)

Commits `eea3af3`…`b4b3fd4`, `2245f5f`, `ffc19f3`. Neutral `NodeKey`/`Tag`
with mirrored ordering and C4 assertions; all stored node structures migrated.
NodeId 89 → 62, N0 = 22/20 conversions; golden identical, 330 tests, .so
delta 0.

## Phase 2 — `DomRead` (done, main)

Commits `75ecbd8`, `7bfb00c`, `f41f92e`, `7c1d8d1`, `2b582ad`. Six files read
the DOM only through GAT handles; zero engine `Node`/`element_data`/`text_data`
usage remains (only `D::Node` projections). G5 A/B: render 48.4 vs 49.2 ms,
hit_test 4.37 vs 4.65 us, word_at ~9.1 vs ~10.6 us. .so −4 KiB, same symbols.

## Phase 3 — `InlineRead` (done, main)

Commits `36fb664` (ink move), `c942271` (port + geometry + map split), docs
`fd2cf4a`. Line collection 5.1 ms/chunk (5.4 baseline), TextLayout 0 outside
engine/, `.so` 21 178 244 B, same symbols.

## Phase 4 — `TextQuery` (done; developed on `engine-port/phase4-text-query`, merged)

| commit | what |
| --- | --- |
| `43b6a38` | dense interaction goldens before any text move |
| `66d37f0` | classification of every text.rs function (W/K tags, new W7) |
| `d604585` | `TextQuery::word_range` (Cluster boundaries, K2) |
| `5018b7d` | `TextQuery::word_from_point` |
| `c11265d` | `common_ancestor` through DomRead (query.rs conversions gone) |
| `58a98ca` | `TextQuery::segment_x_bounds` (W7) |
| `4677d65` | `content_origin` / `text_offset_at_point`; hit_test ported |

`reading/text.rs` now names no engine node type or inline-layout field:
interaction paths go through `DomRead`/`InlineRead`/`TextQuery`; page/line
bookkeeping, XPointer resolution, text joining and result assembly remain as
the classification table lists. The K2 U+FFFC drop stays in `page_text`
(string-level, no engine access).

### Phase 4 gates

- G1: fmt and `clippy --workspace --all-targets -D warnings` clean.
- G2: 330 passed, 0 failed, 6 ignored.
- G3: dense interaction goldens (5 points per line, per-line digests)
  byte-for-byte identical at every step; three-run determinism at the start.
- G4: armv7 `cargo check` clean; `deslop-please` `ok`.
- G5 (phase end, order-controlled 30-round A/B vs the Phase 3 commit, same
  window): open+layout −0.7 %, render and hit_test/word_at inside their bands,
  accounted resident bytes exactly equal. The isolated line-stage timer read
  high in one window (5.3→5.8 ms/chunk) without a corresponding layout-pass or
  open regression; classified as timer distribution noise.
- G6 (phase end): `.so` 21 182 340 B (delta 0 vs baseline), same exported
  symbols.
- G7: Node 8, NodeId 7, ParleySelection/PositionedLayoutItem 0, TextLayout 0;
  into_engine 13 / from_engine 11.

## Phase 5 — `LayoutEngine` port (next)

Creation (`create_document` + settle), HTML preprocessing classification (D3),
painting merge (`paint_scene`/viewport/placed images into one paint call),
resource-provider decision, `FontHandle` alias (D1 leak), `ActiveEngine` type
alias behind the `engine-blitz` feature, MathML measurement entry. Read first:
`create_document`, `reading/render.rs`, `document/layout_pass.rs`, `net.rs`,
`mathml.rs`, `paint/svg.rs`.

## Blocked / open

Nothing is waiting on a human. D1/D2 deferrals unchanged.

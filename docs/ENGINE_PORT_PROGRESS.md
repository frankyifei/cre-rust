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
NodeId 89 → 62, .so delta 0.

## Phase 2 — `DomRead` (done, main)

Commits `75ecbd8`, `7bfb00c`, `f41f92e`, `7c1d8d1`, `2b582ad`. Six files read
the DOM only through GAT handles; zero engine `Node` usage outside `engine/`.
G5 A/B: render 48.4 vs 49.2 ms, hit_test 4.37 vs 4.65 us. .so −4 KiB.

## Phase 3 — `InlineRead` (done, main)

Commits `36fb664`, `c942271`, docs `fd2cf4a`. Line collection 5.1 ms/chunk
(5.4 baseline), TextLayout 0 outside engine/, .so 21 178 244 B.

## Phase 4 — `TextQuery` (done; branch `engine-port/phase4-text-query`, ff-merged)

Commits `43b6a38` (dense goldens), `66d37f0` (classification), `d604585`,
`5018b7d`, `c11265d`, `58a98ca`, `4677d65`, docs `9f7c583`. `reading/text.rs`
names no engine node or inline-layout type; dense interaction goldens identical
at every step. G5: open −0.7 % (30-round A/B), render/hit/word in band, memory
exact. .so 21 182 340 B.

## Phase 5 — `LayoutEngine` (done; the C9 image decision resolved)

| commit | what |
| --- | --- |
| `4b5c121` | `LayoutEngine` port, `ActiveEngine` alias, `engine-blitz` feature guard, `settle` moved |
| `6978a55` | MathML fence fitting moved to `engine/math_measure.rs`; CSS marker helper to style.rs |
| `6200ccd` | `FixedLayout` and `css_page_geometry` moved to leaf modules (cycle-free create) |
| `fbf5a4e` | chunk creation moved to `BlitzEngine::create(LayoutRequest)` |
| `6ba21ef` | `scroll` / `paint` port, `FontHandle = Arc<FontContext>` (D1 leak) |
| `ebe832d` | image/SVG raster glue and `href_key` moved into `engine/image.rs` (C9 decision) |
| `8a9d0b4` | image placement merged into `paint` (`PaintRequest` carries ids, cache, resources, output) |

Done:

- **Creation** — the whole preprocessing pipeline, `from_html` and `settle`
  live in `engine/blitz.rs`. `LayoutRequest` carries primitives, engine types
  and `cre_mathml::MathFont` only (no crate-root or support type), so `engine/`
  does not depend on the root. The MathML font decision is taken by the
  callers and passed ready; the fence measurement itself
  (`fit_stretched_fences`, including its `handle_messages` round) runs inside
  the adapter, which is the plan's measurement entry point.
- **D3 classification** — reader-setting inputs (font size, embedded styles,
  stylesheet, margins) come from the upper layer through the request; rewrites
  that exist because of a Blitz gap live in the adapter's pipeline; call order
  and bytes are unchanged (the golden master proves it).
- **Painting** — `scroll(doc, y)` and `paint(doc, &mut PaintRequest, scene)`
  moved. The raster glue (`ImageRaster`, SVG rasterising, placeholders,
  `collect_placed_images`) now lives in `engine/image.rs`, so `paint` places
  the page's pictures and then records the scene; `render.rs` passes only
  primitives, engine-owned types and an output vector.
- **Resources decision (5.4)** — the provider logic stays in `net.rs` (it
  implements `blitz_traits` net traits re-exported by `engine/`); only the
  `Arc<dyn NetProvider>` handle crosses the port. Revisit when a second engine
  exists.
- **Fonts (D1)** — `FontHandle = Arc<FontContext>` is the tracked leak; font
  construction untouched (C10).

Final gates: golden master byte-for-byte identical (bitmaps included),
330 tests, clippy, armv7 and deslop clean; order-controlled A/B against the
Phase 4 commit: render +0.46 % (15 rounds), open −0.67 % (15 rounds),
hit_test +0.16 % and word_at −2.2 % (20 rounds); accounted resident bytes
exactly equal; `.so` 21 178 244 B (−4 KiB) with the same symbols. Metrics:
`NodeId` 0, `Node` 6, `HtmlDocument` 4,
`ParleySelection`/`PositionedLayoutItem`/`TextLayout` 0; into_engine 13,
from_engine 11.

### C9 resolved — image placement inside `paint`

The reviewer chose moving the raster glue into `engine/`: `ImageRaster`, the
SVG rasteriser, the placeholder/page-fit caches, `collect_placed_images` and
the resource-key helper now live in `engine/image.rs`, so `paint` can place
the page's pictures before recording the scene without naming an upper-layer
type. The fixed-layout branch now places images before recording (the reflow
branch already did); the golden page bitmaps are identical, so behaviour is
preserved. The public SVG helpers and the inline-SVG rewriting stay in
`paint/svg.rs` and call into the engine module.

## Phase 6 — contract tests and `TextOnlyEngine` (next after the C9 decision)

Wrap engine-independent test modules as `contract_*<E: LayoutEngine>()`,
instantiate for Blitz, add the test-only `TextOnlyEngine`, and use a method it
cannot implement as a signal that a trait leaked a Blitz assumption.

## Phase 8 — documentation and guard rails

ARCHITECTURE.md rewrite, deferral records (D1/D2), CI metrics/convention
checks, size-of assertions, deslop at zero.

## Blocked / open

Nothing is waiting on a human. Phase 5 is complete; Phase 6 is next, then
Phase 8 (Phase 7 stays deferred per D2).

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

## Phase 5 — `LayoutEngine` (in progress; one C9 decision needed)

| commit | what |
| --- | --- |
| `4b5c121` | `LayoutEngine` port, `ActiveEngine` alias, `engine-blitz` feature guard, `settle` moved |
| `6978a55` | MathML fence fitting moved to `engine/math_measure.rs`; CSS marker helper to style.rs |
| `6200ccd` | `FixedLayout` and `css_page_geometry` moved to leaf modules (cycle-free create) |
| `fbf5a4e` | chunk creation moved to `BlitzEngine::create(LayoutRequest)` |
| `6ba21ef` | `scroll` / `paint` port, `FontHandle = Arc<FontContext>` (D1 leak) |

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
- **Painting (first half)** — `scroll(doc, y)` and `paint(doc, PaintRequest,
  scene)` moved; `render.rs` passes only primitives and keeps the
  scroll → place images → record order.
- **Resources decision (5.4)** — the provider logic stays in `net.rs` (it
  implements `blitz_traits` net traits re-exported by `engine/`); only the
  `Arc<dyn NetProvider>` handle crosses the port. Revisit when a second engine
  exists.
- **Fonts (D1)** — `FontHandle = Arc<FontContext>` is the tracked leak; font
  construction untouched (C10).

Checkpoint gates: golden master byte-for-byte identical (bitmaps included),
330 tests, clippy, armv7 and deslop clean; 20-round order-controlled A/B:
render +0.15 %, 30-round open +0.40 %, hit_test/word_at in band; accounted
resident bytes exactly equal; `.so` 21 178 244 B (−4 KiB) with the same
symbols. Metrics: `NodeId` 0, `Node` 8, `HtmlDocument` 7,
`ParleySelection`/`PositionedLayoutItem`/`TextLayout` 0; into_engine 13,
from_engine 11.

### OPEN (C9) — image placement inside `paint`

The plan merges `collect_placed_images` into `paint`. That function needs
`ImageRaster` and `ResourceSource`, which live in `paint/svg.rs`/upper layers
and themselves use `cre-lib` types; naming them from `engine/` closes a module
cycle, and the plan does not define an image-source port. Per C9 this is
written down instead of inventing a design: either an image-source port
(engine-side trait returning decoded plates/decode requests) or moving the
raster/cache glue into `engine/` must be chosen by a human. Until then,
`render.rs` keeps the scroll → `collect_placed_images` → `paint` order and the
upper layer feeds `cre_paint::PlacedImage`s to the rasterizer as before.

## Phase 6 — contract tests and `TextOnlyEngine` (next after the C9 decision)

Wrap engine-independent test modules as `contract_*<E: LayoutEngine>()`,
instantiate for Blitz, add the test-only `TextOnlyEngine`, and use a method it
cannot implement as a signal that a trait leaked a Blitz assumption.

## Phase 8 — documentation and guard rails

ARCHITECTURE.md rewrite, deferral records (D1/D2), CI metrics/convention
checks, size-of assertions, deslop at zero.

## Blocked / open

- **C9 decision** above (image placement in `paint`). Everything else in
  Phase 5 that does not depend on it is landed.

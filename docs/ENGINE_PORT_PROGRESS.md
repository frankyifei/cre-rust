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

### MathML translator folded into the adapter (follow-up)

MathML exists only because Blitz does not implement it, so a separate
`cre-mathml` crate claimed a general capability it does not have. The whole
crate now lives in `engine/mathml/` (font, measure, metrics, render, CSS and
tests); the workspace crate is gone, along with the `MathMetrics::from_font_*`
/ `metrics_for_face` helpers that only the old public API needed. The adapter
builds `MathFont` from `LayoutRequest::fonts` when the chunk contains
`<math`, so `LayoutRequest` no longer names any MathML type. Call order and
bytes are unchanged; the golden master stayed identical.

## Phase 6 — contract tests and `TextOnlyEngine` (done)

Done:

- **Port-level contracts** (`testing/contracts.rs`, commit `6b249f1`):
  XPointer round trip (page → XPointer → page, plus position → node →
  position for text pages), line-table sanity (ordered ranges, inside the
  block text, vertical order, exactly one owning page window), word
  highlight (`hit_test`/`word_at` ↔ `segment_x_bounds` round trip via the
  highlight midpoint) and hidden text (`display: none` text is a DOM node
  but never a rendered one). Plan deviation: the plan proposed wrapping the
  engine-independent parts of `tests/api`, `layout` and `render`, but those
  drive the concrete `Document` facade, which stays non-generic (a type
  alias selects the engine, D2); the contracts therefore cover the same
  behaviours at the port level.
- **`TextOnlyEngine`** (`testing/text_only.rs`, commit `587416a`): fixed
  character width and line height, a tiny html/body/p/span model, no CSS,
  no painting. It implements every port and passes every contract
  unchanged, plus a lifecycle contract (create, settle, relayout at another
  font size, drop) run for both engines. No contract needed rewriting, so
  Phase 6 found no Blitz assumption leaking through the ports.
- Sharing the contracts needed `DomRect` and `TextPiece` as `#[cfg(test)]`
  re-exports from `engine/`; the product never names them.

Gates: 332 tests, clippy, armv7 and deslop clean, golden master byte-for-byte
identical (bitmaps included), seam metrics unchanged (TOTAL row identical,
D1 violations 0).

## Phase 8 — documentation and guard rails (done)

Done:

- **ARCHITECTURE.md** ("The engine seam", commit `2c7bb04`): the module's
  two halves (ports and neutral values vs the Blitz adapter), the neutral
  types, adapter responsibilities, feature/alias selection, a five-step
  "how to add an engine" checklist, and the D1/D2 deferrals with their
  revisit conditions. The crate table no longer lists `cre-mathml`, and the
  MathML section points at `engine/mathml/`.
- **REFACTOR_PLAN.md section 7** records the seam's status after the port
  work; section 9 question 4 is answered (one module now, crate split
  deferred per D2).
- **CI guard rails** (commit `5aa56d7`): the rust job runs
  `scripts/engine_seam_metrics.sh` and fails on any font symbol outside the
  D1 allowlist or any `paint_scene` outside `src/engine/`, and greps for
  `dyn` uses of the five engine traits. The `size_of` assertions for
  `NodeKey` and the line-table entry already run in the test step, and
  deslop stays at zero diagnostics.
- **Residual leak fixes found while preparing the gate**:
  `render_page_color_with_stats` still called `set_viewport_scroll`,
  `collect_placed_images` and `paint_scene` directly (commit `97e0be9` -
  now `scroll` + `PaintRequest` + `paint`; the colour-render tests and the
  golden bitmaps are unchanged), and the layout functions still named
  `HtmlDocument` (commit `16f5366` - `engine::EngineDoc` names the
  associated type once).

Final metrics: `HtmlDocument` 4 -> 0, `paint_scene` 2 -> 0. `Scene` stays 2
(anyrender's command list is the shared paint interface, the one allowed
exception), the `Node` cells are generic `D::Node` port projections, and two
doc comments still spell `BaseDocument` and `Cluster`. G5/G6 were not re-run:
the Phase 8 code changes are the colour-render call sequence (covered by
`tests/render/*` and the golden master) and a type alias, neither of which
the benchmark paths exercise.

## Phase 7 — full neutralisation: the API and adapter crates (done)

Done (the user directed Phase 7 after Phase 8):

- **Prerequisite moves.** The engine-gap HTML/CSS rewrites left `cre-lib`
  for `cre_book::preprocess` (and `normalize_family_name` for
  `cre_book::fonts`), because an adapter crate cannot depend on `cre-lib`;
  the function tests moved with them. `parse_fixed_layout`/`FixedLayout`
  joined `cre_book::html` in the split commit's preparation.
- **D1 fonts** (`efd7886`): `LayoutEngine` gained an opaque
  `Fonts: Clone + Send + Sync` and `create_fonts(fonts, preferred_family)`;
  the adapter builds and owns the fontique context, and `cre-lib` no longer
  names a font symbol anywhere (the D1 metrics allowlist is empty).
- **Neutral resources** (`b4b797e`): `NetProvider::fetch(url) ->
  Result<Arc<[u8]>, String>` replaced the containers implementing Blitz's
  callback provider; a bridge in the adapter converts with
  `Bytes::from_owner`, so shared buffers stay shared, and `EmptyNet` keeps
  `is_noop == false` to preserve the engine's pending-resource timing.
- **The split** (`c2f9dd7`): `cre-engine-api` holds every neutral type,
  trait and request plus the raster glue and `page_geometry`;
  `cre-engine-blitz` holds the adapter (engine, DOM/inline/text impls,
  image placement, ink, fence measurement, MathML) and is the only crate
  that depends on `blitz-*`/`parley`. The orphan rule forces a local
  `BlitzDocument` wrapper (`Deref` to `HtmlDocument`) as
  `LayoutEngine::Doc`; `SelectorHandle` now carries a `Box<dyn Any>` the
  adapter downcasts; `NodeKey`'s `NodeId` conversions became an adapter
  trait. `cre-lib` is the API plus a re-export shim, the engine aliases and
  the one-of-one feature guard, with no direct engine dependency.
- **A third hidden paint-path leak** surfaced during the split:
  `document/query.rs` (image hit-testing before the first render) still
  called `set_viewport_scroll`; it now uses `ActiveEngine::scroll`
  (`7558101`).
- **Size recovery.** Without cross-crate inlining hints the device `.so`
  grew 88 KiB (unwind tables included), over G6. `#[inline]` on the port
  implementations restored ThinLTO's merging: the final armv7 `.so` is
  21 190 532 B, +12 288 B vs the pre-split build (inside +16 KiB) with the
  exported symbol set unchanged (same SHA-256).
- **G5** (interleaved A/B against a worktree at `7558101`): open+layout
  224-231 ms vs 225-248 ms; hit_test 4.34-4.45 vs 4.30-4.49 µs; word_at
  9.41-9.57 vs 9.16-9.53 µs; accounted memory fields identical. The
  differences sit inside both trees' run-to-run spread.
- **Guard rails**: CI now requires `cre-engine-blitz` to be the only
  dependent of `blitz-*`/`parley` and `cre-lib`/`cre-engine-api` to stay
  engine-free (direct dependencies); the D1 allowlist is empty. Gates:
  332 tests, fmt, clippy, deslop, golden master byte-for-byte identical.

## Blocked / open

Nothing is waiting on a human. Phases 0-8 are complete, including the
Phase 7 crate split the plan had deferred; D1 and D2 are resolved.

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

## Phase 4 — `text.rs` classification (TextQuery)

Plan rule: logic another engine would still need stays in the upper layer
(semantics); logic that only compensates for a Blitz/parley defect goes into
the adapter, tagged with the matching W/K item from
`docs/blitz-beta6-workaround-review.md` (a new W7 covers justifications, see
below).

| function | class | note |
| --- | --- | --- |
| `page_text_boxes`, `page_text`, `text_at` | semantics | page iteration and joining; `page_text` drops U+FFFC (K2) — that drop moves with page-text building later |
| `hit_test` | mixed | line lookup and HitResult assembly stay; `word_from_point` is a parley call that moves to the adapter (K2) |
| `parley_word_byte_range` | adapter | `Cluster` word boundaries -> `TextQuery::word_range(block, byte)` (K2) |
| `word_at` | semantics | assembles WordHit; box comes from the adapter |
| `word_box` | adapter | `Selection` geometry -> `TextQuery::segment_x_bounds` (W7) |
| `nearest_word_at` | semantics | word scanning, direction and ordering over public queries |
| `boxes_between_xpointers` | semantics | range clipping; x bounds from the adapter |
| `parley_segment_x_bounds` | adapter | glyph-run extent and `Selection::geometry` fallback; justification and hanging-advance corrections are W7 |
| `line_box_from_xpointer`, `point_from_xpointer` | semantics | position -> page/point over line boxes |
| `page_links` | semantics | per-character href runs via `source_element_at` (ported) and `nearest_link` |
| `text_between_xpointers` | semantics | text assembly over clipped lines |
| `clipped_lines_between_xpointers` | semantics | page-line slicing by XPointer range; no parley |
| `line_relative_chars` | semantics | over `inline_text` (ported) |
| `selection` | semantics | rect/text assembly from page lines and hit points |
| `page_meta`, `page_text_boxes_with_lines`, `page_text_lines` | semantics | snapshot boxes through the ports; U+FFFC drop (K2) stays here for now |
| `continues_same_line`, `join_text_boxes`, `word_ranges`, `direction_matches`, `word_sort_key` | semantics | pure text/geometry helpers |
| `source_element_at_line_offset` | ported | now `InlineRead::source_element_at` |
| `sorted_spine_chunks` | semantics | spine map ordering |
| `common_ancestor` | port | DOM parent walk -> `DomRead` (removes the query.rs conversions) |

W7 (new, not in the beta.6 review): `Selection::geometry` reports a middle
line's width as its plain advance, leaving justification out, and the
glyph-run extent includes the hanging whitespace past the line end. Both were
corrected locally; another engine may or may not need the same corrections, so
they live in the adapter and stay tagged here.

## Phase 4 — `TextQuery` findings

- **Dense sampling.** Five points per line (10/30/50/70/90 % of the width at
  mid-height) with hit_test and word_at, recorded as one SHA-256 per line; the
  golden grew 2.5 MB -> 4.4 MB and the verify run to ~50 s. The plan's "every
  word boundary" is approximated by the five word_at probes per line: a wider
  x sweep multiplied the run time without exercising a different code path
  (word_at itself resolves the boundary). The three-run determinism check was
  repeated after the change.
- **Branch.** Phase 4 was developed on `engine-port/phase4-text-query` as the
  plan asks, with the dense goldens generated and committed before any text
  code moved; the branch was fast-forward merged to main at the phase end.
- **Port shape.** `TextQuery` (supertrait `DomRead`) carries `word_range`,
  `word_from_point`, `segment_x_bounds`, `content_origin` and
  `text_offset_at_point`. Each was moved as an unchanged body first; no logic
  changed while moving.
- **W7.** `Selection::geometry` reports a middle line's width as its plain
  advance (justification missing) and glyph runs include hanging whitespace;
  `segment_x_bounds` keeps the glyph-run measurement for whole lines and the
  selection geometry for partial ranges. Another engine may need the same
  corrections, so they stay in the adapter and tagged.
- **Zero-engine text.rs.** `reading/text.rs` no longer names an engine node
  type, inline-layout field or parley interaction type. The K2 U+FFFC drop
  remains in `page_text` because it is a string-level trim over TextBoxes, not
  an engine read.
- **Measurement nuance.** The per-chunk `lines=` stage timer read ~9 % high in
  one window while a 30-round order-controlled A/B showed open+layout −0.7 %
  and the layout pass within noise; the per-stage timer is a single
  `Instant` window per chunk and was treated as distribution noise, with the
  gated metrics (open, render, hit_test, word_at, memory) as the decision.

## Phase 5 — `LayoutEngine` findings

- **Request without upper-layer types.** `LayoutRequest` carries primitives
  and engine types only (Phase 5 first carried `cre_mathml::MathFont`; the
  follow-up fold removed it - see Phase 6). Naming `DocumentOptions`,
  `PageMargins` or `FontBlob` from `engine/` would close a module cycle (the
  root and `support` already depend on `engine/`), so `FixedLayout` moved to
  style.rs and `css_page_geometry` into the adapter first, and the request
  copies the reader settings field by field.
- **Math font decision in the adapter.** The old pipeline built
  `cre_mathml::MathFont` from the font blobs only when the chunk contains
  `<math`. The adapter now does that check inside `BlitzEngine::create`
  (on the pre-rewrite HTML, which no later rewrite changes in this
  respect), builds the font from `LayoutRequest::fonts` and inserts the
  MathML style sheet; the follow-up fold moved the whole translator into
  `engine/mathml/`. The fence measurement loop (`handle_messages` after
  styling) lives in `engine/math_measure.rs` and is the plan's measurement
  entry point.
- **D3 classification.** Reader-setting inputs (font size, embedded styles,
  stylesheet, margins) are owned by the upper layer and carried by the
  request; rewrites that compensate for Blitz gaps (multi-column, table
  widening, inline borders, captions, ruby, MathML, fixed-layout and
  page-picture style insertion) live in the adapter pipeline. The call order
  and every byte are unchanged — the golden master, including line-table
  digests and page bitmaps, stayed identical when the whole pipeline moved.
- **Resources.** `net.rs` keeps the provider implementations; they implement
  `blitz_traits` net traits through the `engine/` re-exports, and only
  `Arc<dyn NetProvider>` crosses the port. A neutral resource port is deferred
  until a second engine exists; recorded rather than invented.
- **D1 leak.** `FontHandle = Arc<FontContext>` is the one engine type crossing
  the port; font construction is untouched (C10). Remove it with the font
  work.
- **Paint order.** `scroll` is separate from `paint` because the document
  must be scrolled before page-local rectangles are read. The C9 decision
  (reviewer: move the raster glue) put `ImageRaster`, the SVG rasteriser and
  `collect_placed_images` in `engine/image.rs`; `paint` now collects the
  page's pictures and then records the scene. `href_key` moved with them
  (support/hyperlinks imports it back), and `FontBytes` names the same trait
  object as `FontBlob` so no support type crosses the seam. The fixed-layout
  branch now places images before recording; the two orders had no observable
  interaction (golden page bitmaps identical).
- **Feature guard.** `engine-blitz` is the default feature; the
  `compile_error!` guard fails a build with no engine selected. Adding a
  second engine must extend the guard to reject two selections (features are
  additive).

## Phase 6 — contract findings

- **Deviation from the plan's wording.** The plan proposed wrapping the
  engine-independent parts of `tests/api`, `layout` and `render` as generic
  `contract_*` functions. Those tests drive the concrete `Document` facade,
  and Phase 5 deliberately kept it non-generic (an `ActiveEngine` alias,
  D2), so a generic shell cannot compile without inventing a second facade.
  The contracts instead exercise the same behaviours at the port level:
  page ↔ XPointer round trip, line-table sanity, word highlight ↔ hit test,
  hidden-text filtering and the document lifecycle.
- **Word highlight is a round trip, not containment.** Sampling a point and
  asserting it lies inside its word's highlight fails past the end of a
  line's glyphs (trailing spaces and justified lines make the line box
  wider than the paint), and production still returns the last word there.
  The contract samples a point, asks for the word, measures the word's
  highlight with `segment_x_bounds` and requires the highlight's midpoint to
  resolve back to the same word - an invariant both engines satisfy.
- **Lifecycle contract.** "Open, relayout after a settings change, close"
  is expressed as: create and settle a document, run the walking contracts,
  create a second document at another font size (the relayout), run the
  contracts again, then drop both (closing is `Drop`). It is generic over
  the engine and runs for Blitz and `TextOnlyEngine`.
- **`TextOnlyEngine` found no leak.** Fixed-width lines, a minimal
  html/body/p/span DOM and self-consistent word/hit-test semantics satisfy
  every contract unchanged, so no trait had to be revised after the
  contracts landed on Blitz. The `[data-spine-index]`, selector and
  client-rect methods were simply never exercised on paths the contracts
  take; that stays recorded rather than invented, and Phase 8's conventions
  can extend the fixture if a second production engine ever needs them.
- **Test-only re-exports.** A second engine must name `DomRect` and
  `TextPiece` to implement the ports, while the product never does; they are
  `#[cfg(test)]` re-exports from `engine/` so the unused-import lint stays
  clean in release builds.

## Phase 8 — guard-rail notes

- **The metrics script counts text, comments included.** "Zero Blitz /
  parley symbols outside `engine/`" is therefore enforced as the D1
  allowlist being clean plus `paint_scene` being zero; `Scene` stays
  allowed (anyrender's command list is the plan's exception), the `Node`
  cells are generic `D::Node` projections and two comments mention
  `BaseDocument`/`Cluster` for explanation. Stripping comments in the
  script was rejected: it changes the recorded baseline for no behavioural
  win.
- **A second paint path survived Phase 5.** `render_page_color_with_stats`
  still called the Blitz document directly because the grayscale path and
  the colour path were ported separately; the guard-rail grep for
  `paint_scene` found it. When a port method exists, grep for the engine
  spelling it replaced (`set_viewport_scroll` next to `scroll`) at every
  phase end.
- **Trait objects.** The engine traits are generic over the document type
  and return `impl Trait`, so `dyn LayoutEngine` (or any of the read
  ports) cannot compile and must never be made possible by object-safe
  rewrites. CI fails on the pattern.

## Phase 7 — split findings

- **Orphan rule needs a local document type.** `cre-engine-blitz` cannot
  `impl cre_engine_api::DomRead for blitz_html::HtmlDocument` (both
  foreign). `LayoutEngine::Doc` is therefore a local `BlitzDocument`
  wrapper with `Deref`/`DerefMut`; the trait impls target the wrapper and
  all bodies keep operating on the inner document.
- **Selector handles.** The engine representation behind `SelectorHandle`
  sits in a `Box<dyn Any>` that only the adapter downcasts. One small
  allocation per parsed break-rule selector; page-break rules are parsed
  once per chunk, so this is off the hot path.
- **Cross-crate inlining is a size gate, not only a speed gate.** Without
  hints, ThinLTO left the armv7 `.so` 88 KiB larger (the symbol sum barely
  moved; `.text`, unwind tables and relocations grew, i.e. functions were
  no longer merged). `#[inline]` on the port implementations brought it to
  +12 KiB. If a second engine is added, add the same hints to its port
  impls before reading G6.
- **`NetProvider` bridge.** Providers return `Arc<[u8]>`; the adapter
  converts with `Bytes::from_owner` (no copy). `EmptyNet` deliberately
  returns `is_noop == false`: the engine treats a no-op provider specially
  when registering pending resources, and the pre-split behaviour answered
  synchronously.
- **Where neutral glue lives.** `ImageRaster` and the SVG/PNG helpers are
  in `cre-engine-api` because the paint request, the resource providers
  and the public SVG API all use them; the HTML/CSS compatibility rewrites
  are in `cre_book::preprocess` because both the adapter and the
  stylesheet provider need them (the plan's D3 "adapter pipeline" is
  split across the adapter crate and that shared module for this reason).
- **Three scroll/paint bypasses existed, not one.** After the colour
  render path (`97e0be9`) came `document/query.rs`'s pre-render scroll
  (`7558101`). The lesson stands: when a port method replaces an engine
  call, grep for the engine spelling everywhere (`set_viewport_scroll`,
  `paint_scene`, `handle_messages`) at every phase end.

## Font parsing for glyphs (2026-12-14, `ae83be5`)

`cre-paint` (glyph outlines, glyph masks) and `cre-engine-blitz`
(selection ink, MathML metrics) read font files through `skrifa` instead
of `ttf-parser`. `skrifa` is a neutral font library, not an engine type:
`cre-engine-api` still names no font type, `cre-lib/src` is untouched,
and the D1 allowlist stays empty. It is the reader parley/fontique
already resolve (skrifa 0.49 -> read-fonts 0.46, the release
`cre-lib/src/fonts.rs` reads), so the lockfile lost `ttf-parser` and
gained no version.

- Outlines draw through `OutlinePen` with `Size::unscaled()` and the
  existing pen-side `size / units_per_em` scale, so glyph masks stay
  byte-identical (ten-page A/B below).
- Ink bounds use `GlyphMetrics::bounds`, the control-point bounds
  ttf-parser computed from its dummy outline; CFF is covered by the
  same path (bounds from the outline) as before.
- MATH constants and fence ink come from `skrifa::raw` (read-fonts)
  with the same units and filtering; the family name comes from
  `localized_strings` (first record of each id).
- A/B: ten fixture pages (Latin, CJK fallback, CFF OTF, MathML, tables,
  drop caps, md/fb2/txt) rendered byte-identical before and after. The
  golden master fails on the same books at the same columns before and
  after, so the pre-existing drift on this machine is unchanged.

## Measurement method

G5 micro-benchmarks move by a few percent with WSL2 load; at a phase end, an
out-of-band median is re-checked with an interleaved A/B against a worktree at
the phase-start commit in the same time window. Phases 1–3 found no
regressions (Phase 3: line collection 5.1 vs 5.4 ms/chunk, render 53.2 vs
57.0 ms, hit_test 4.25 vs 4.54, word_at 9.08 vs 10.18).

## Tracked leaks (D1)

Resolved in Phase 7: the font handle is the engine's own opaque `Fonts`
type, and no `cre-lib` file names a font symbol (allowlist empty).

## Deferred (D2)

Resolved in Phase 7: `cre-engine-api` and `cre-engine-blitz` are separate
crates; `cre-lib` selects the adapter through the `engine-blitz` feature.

## Problems needing a human decision

None.

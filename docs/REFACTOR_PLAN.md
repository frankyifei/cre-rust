# Refactor plan — structural debt and long-term maintainability

Status: draft for review, 2026-12-05.

This plan is driven by `deslop-please` 0.2.0 (deep modules, narrow interfaces) run
over the workspace on 2026-12-05, cross-checked against the refreshed graphify
knowledge graph (2 964 nodes, 7 492 edges, 165 communities) and the open items in
[`REVIEW.md`](REVIEW.md). It is a proposal, not a commitment: the phase order,
scope and acceptance criteria are the parts to review.

The goal is maintainability, not feature work. Engine replacement is treated as a
secondary constraint (Section 7): the refactor should make the renderer boundary
narrower and replaceable, but migrating engines is explicitly out of scope.

## 1. Inputs and baseline

| Input | Result |
|---|---|
| `deslop-please` | 56 diagnostics: 3 module cycles, 2 tangles, 43 field leaks, 1 shallow module, 2 wide directories, 5 long files |
| `graphify` report | 2 964 nodes, 7 492 edges, 165 communities; god nodes `DocumentOptions` (61 edges), `Document` (60), `doc_ref()` (59), `push_str()` (56), `Doc` (45), `PageWindow` (34) |
| `REVIEW.md` | R1–R44; 22 still open or partial (R1–R3, R5, R7–R9, R12–R15, R17–R21, R26 partial, R39–R41, R43, R44), most of them structural |
| Workspace size | about 40.7k lines of Rust in the crate `src` trees across 14 crates (43.4k workspace-wide per REVIEW.md); `cre-lib` alone is 15.1k lines, of which `lib.rs` is 5.2k |

All findings reproduce with `cargo fmt --check`, `cargo clippy --workspace
--all-targets` and `cargo test --workspace` currently green. The refactor must
keep that true at every commit.

## 2. What the diagnostics actually say

### 2.1 The lint families map to five big structural stories

The 56 diagnostics are not independent defects. Grouped by root cause:

1. **`Document` is a god object whose methods are spread across eight modules.**
   `Document` is declared in `cre-lib/src/lib.rs` and built up by `impl` blocks
   in `document.rs`, `layout.rs`, `render.rs`, `text.rs`, `navigate.rs`,
   `search.rs` and `lib.rs`. Methods in those files call each other's methods and
   reach into `pub(crate)` fields, which produces the
   `document → layout → render → document` module cycle, the
   `Document / ChunkLayoutPass / ChunkLayoutWork` tangle, the `PageTable::pages`
   and `PageTable::chunks` leaks (31 and 13 access sites in 6 and 4 modules), the
   `Document::toc` / `Document::metadata` leaks, and the 5 242-line `lib.rs`.

2. **`PageTable` owns a good state machine but exposes its internals as slices.**
   `page_table.rs` is well designed at the state level (`Unlaid` / `Fresh` /
   `Stale`), but callers read `pages()` and `chunks()` directly and reason about
   page numbers themselves. The graph confirms this is the busiest data path:
   `PageWindow` is a top-9 god node with 34 edges, and the page table is the
   bridge between layout, navigation, search and text.

3. **`cre-lua` is a thin field-manipulating wrapper, not an interface.** 34 of
   the 43 field leaks are `Doc` fields accessed by free functions in the same
   5 088-line file: `Doc::inner` alone is touched in 86 places, `properties` in
   16, `page_map` in 15. The Lua module re-implements state management instead of
   exposing a narrow `Doc` API; the same file also carries the FFI entry points
   (R1–R3) and the deferred-relayout flags.

4. **The container crates leak their container, and one is shallow.**
   `EpubBook::manifest`, `EpubBook::resource_provider` and
   `ResourceCache::entries` are read from other modules; `Pdb::name` is read by
   both KF8 and MOBI. `cre-pdb` exposes 33 of its 65 functions
   (`shallow-module`): callers see `Tag`, `Exth`, `MobiHeader`, `IndexEntry`,
   `Index`, etc. instead of asking `Pdb` questions.

5. **Two files are doing too much at once.** `cre-lib/src/lib.rs` (the engine
   facade), `cre-lua/src/lib.rs` (FFI + state), `cre-epub/src/lib.rs`
   (container + HTML + resources), `cre-paint/src/lib.rs` (raster + glyphs +
   images) and `cre-mathml/src/lib.rs` (15 mutually recursive render handlers)
   are all over the 2 000-line threshold, and `cre-lib/src/` and
   `cre-lib/tests/` exceed the 15-entry directory threshold.

### 2.2 The full diagnostic inventory

| Lint | Count | Locations |
|---|---|---|
| `module-cycle` | 3 | `cre_book`: `memory ↔ chunk`, `resources ↔ images`; `cre_lib`: `document ↔ layout ↔ render` |
| `tangle` | 2 | `cre_lib`: `Document / ChunkLayoutPass / ChunkLayoutWork`; `cre_mathml`: 15 `render_*` handlers |
| `field-leak` | 43 | 34 in `cre_lua::Doc`; `PageTable::pages/chunks` in `cre-lib`; `EpubBook::manifest/resource_provider`, `ResourceCache::entries` in `cre-epub`; `Pdb::name`; `StageTimer::last`; `PaintCache::scratch`; `Document::toc/metadata` |
| `shallow-module` | 1 | `cre-pdb`: 33 of 65 functions exposed |
| `wide-directory` | 2 | `cre-lib/src/` (17 entries), `cre-lib/tests/` (19) |
| `long-file` | 5 | `cre-epub/lib.rs` 4 184; `cre-lib/lib.rs` 5 242; `cre-lua/lib.rs` 5 088; `cre-mathml/lib.rs` 2 919; `cre-paint/lib.rs` 3 827 |

The raw report is `graphify-out/.deslop_report.json`; the text form is
reproducible with `deslop-please`.

### 2.3 Where the graph adds information

The community map shows four large regions that the refactor will touch:
"Document layout & worker API" and "Chunked HTML layout pass" (the layout
engine), "Lua document API bindings" and "Lua document callbacks" (the bridge),
"Pagination & page windows", and "Paint scene & blend commands". The graph's
suggested questions point at the same weak spots: the
"Resource metadata & chunk budgets" community has cohesion 0.024 (over-clustered
because `chunk_budgets`/`MemoryPolicy`/`WIDE` are reachable from everywhere),
`DocumentOptions` has 15 inferred edges to `.build()`/`.build_from_sources()`,
and `ResourceSource` is a cross-community bridge between resources, images and
chunking.

Interpretation: `DocumentOptions` and `ResourceSource` are legitimate shared
types, but `Document` and `Doc` are god objects and `PageTable` is a shared
mutable core. Those three are where structural improvements buy the most.

## 3. Principles and rules of engagement

- **Deep modules, narrow interfaces.** Fix by family (a whole lint class or a
  whole module boundary), not one diagnostic at a time. The README of
  `deslop-please` is right that mechanical moves hide debt instead of paying it.
- **Behaviour-preserving commits only.** A structural move and a logic change do
  not share a commit. This also matches the repository rule of one focused
  commit per fix with an English what/why message.
- **Tests and real books are the safety net.** `cargo test` covers the API and
  fixtures; regressions in pagination must also be bisected with real books
  (multi-line paragraphs crossing page boundaries), not just unit tests.
- **Ratchet, don't whitelist.** The allowlist written in Phase 0 is a budget to
  spend down, not a permanent suppression. Every phase lowers it.
- **No engine migration in this plan.** The engine seam (Section 7) is a
  design constraint on Phases 1–2, not a workstream of its own.

## 4. Roadmap

Phases are ordered by dependency and risk. Each phase must end with
`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace` and `deslop-please` (allowlist mode) green.

### Phase 0 — Guardrails (small, do first)

Goal: make structural debt visible and prevent new debt from landing.

Steps:

1. Add `.github/workflows/ci.yml` with fmt, clippy, test and an `armv7-unknown-linux-gnueabihf` check (closes R39). Include `deslop-please` as a non-blocking report job first.
2. Write `.deslop-please.allow` from the current baseline:
   `deslop-please --update-allow .deslop-please.allow`, then wire
   `deslop-please --allow .deslop-please.allow` into CI as a blocking job.
3. Add `docs/FFI-SAFETY.md` recording the FFI invariants from R1–R3 (panic
   policy, metatable checks, borrow rules) before touching `cre-lua` (closes
   R44's documentation half).
4. Decide the MSRV story (R41): either enforce 1.91 or raise `rust-version`.

Acceptance: CI runs on every push; a new cycle/tangle/leak fails the build;
allowlist contains exactly the 56 baseline diagnostics.

Risk: low. The only real cost is CI setup time.

### Phase 1 — `PageTable` as the page-list module (cre-lib)

Goal: remove the two largest field leaks and the `page_table ↔ lib` import
cycle; make "which page holds what" one module's business.

Target design (names for discussion):

- `PageTable` exposes queries only: `page_count()`, `page(no) -> PageView`,
  `chunk_of_page(no)`, `pages_in_chunk(chunk)`, `first_page(chunk)`,
  `xpointer_page(key)`, `page_for_anchor(resource, fragment)`,
  `spine_to_chunk(slot)`, `pending_chunks()`, `all_fresh()`.
- `PageMeta` / `ChunkMeta` become opaque or `PageView` (borrowed, read-only)
  so callers cannot index into raw slices.
- Page-number arithmetic (1-based, stand-in pages, `doc_top` accumulation) stays
  inside `page_table.rs`; navigation, search and text ask for pages, not
  indices.
- Keep the existing state machine and property tests as the contract.

Acceptance: zero `PageTable::pages/chunks` field leaks; `page_table` no longer
imports `crate::lib` (the 2-file import cycle is gone); property tests and all
navigation/search tests unchanged and green.

Risk: medium — page numbering is user-visible. Mitigation: pure refactor with
a compile-time shim period; verify with `CRE_*_EPUB` fixtures plus one real
EPUB/KF8 book, bisect per commit.

### Phase 2 — Break the `Document` cycle and split the cre-lib facade

Goal: eliminate the `document ↔ layout ↔ render` cycle and the
`Document/ChunkLayoutPass/ChunkLayoutWork` tangle; get `cre-lib/src/lib.rs`
under control.

Target design:

1. Extract the view/layout parameters that `layout.rs` and `render.rs` currently
   pull back out of `Document` (`chunk_margins`, `layout_options_for_chunk`,
   `fixed_size`, `fixed_page_transform`, `fixed_page_rect`, `memory`) into a
   `ViewGeometry` / `LayoutParams` value owned by the layout module and passed
   in explicitly.
2. Move orchestration (`ensure_layout`, `ensure_page_layout`,
   `drain_background_layouts`) to one layer — `lib.rs` or a `document` module —
   so `layout` and `render` no longer call back into `Document`. Layout becomes
   a function of `(chunk source, params, resources)` returning a `ChunkLayout`;
   render becomes a function of `(page view, document state snapshot)`.
   `ChunkLayoutPass` should take a `ChunkLayoutContext` instead of `&Document`,
   which also dissolves the pass/work/document tangle.
3. Split `lib.rs` along the existing seams into modules: `document/open`,
   `document/query`, `document/settings`, `document/render`, `document/nav`
   (or a `document/` directory), keeping `lib.rs` a re-export facade. This also
   brings `cre-lib/src/` below the 15-entry wide-directory threshold once files
   are grouped into layout/, render/, document/ subdirectories.
4. Fold the `DocumentOptions` god node review into this phase: keep it as the
   public options struct, but stop letting internal modules query it at
   arbitrary depth; resolve it once at open into `ViewGeometry` + `LayoutParams`.

Acceptance: `document ↔ layout ↔ render` cycle and the cre-lib tangle gone
(`deslop-please` reports 0 for both); `cre-lib/src/lib.rs` < 1 000 lines;
`cre-lib/src/` no longer a wide directory; page/pagination golden tests and R9's
single-pipeline invariant (`ensure_chunk` shares `layout_chunk_html`) hold.

Risk: high — this is the heart of the engine. Mitigation: land Phase 1 first;
do this as a sequence of compile-only refactors (move code, then parameters,
then invert calls); run the real-book pagination check after each commit.

### Phase 3 — `cre-lua`: a real `Doc` interface and an FFI boundary

Goal: remove 34 field leaks, split the 5 088-line file, and clear the FFI
safety debt (R1–R3) in a structure that makes it enforceable.

Target design:

1. Add `mod ffi` with one `catch_unwind`-based entry wrapper and metatable/type
   checks in `doc_ref`/`doc_mut` (R1, R2). Every `extern "C-unwind"` function is
   a thin adapter over a safe `Doc` method.
2. Group `Doc`'s ~45 fields into sub-structs with methods:
   `ViewSettings` (width/height/margins/font size/interline/dpi/view mode/
   visible page count), `FontState`, `SelectionState` (`last_range`, `last_boxes`,
   `highlight`), `PageMapState` (`page_map`, `page_map_source`, `page_map_chars`),
   `HistoryState` (`history`, `history_index`), `RenderSettings` (background,
   battery, partial rerendering, render hash inputs), `DocCore` (`inner`,
   callback, flags). Free functions call `Doc`/sub-struct methods instead of
   fields.
3. Fix R3 while restructuring: run load callbacks with the registry borrow
   released and re-acquired.
4. Split `lib.rs`: `doc/mod.rs`, `doc/ffi.rs`, `doc/page_map.rs`,
   `doc/text.rs`, `doc/fonts.rs`, `doc/settings.rs`, `doc/render.rs`.

Acceptance: cre-lua field-leak count 34 → ≤ 3 (the remaining ones should be
documented interface exceptions if any); `cre-lua/src/lib.rs` < 1 000 lines; a
regression test proves a bad userdata argument returns nil instead of reading
arbitrary memory; all existing Lua API tests pass unchanged.

Risk: medium-high — the Lua API is ABI-sensitive. Mitigation: no signature or
return-value changes; FFI wrappers are mechanical; keep the generated module
symbol list identical and diff `nm` output before/after a release build.

### Phase 4 — Container crates: deepen `cre-pdb`, split `cre-epub`, untie `cre-book`

Goal: remove the container leaks and both `cre_book` cycles.

Steps:

1. `cre-pdb`: make `Pdb` the interface. Callers get `records()`,
   `record(index)`, `is_mobi()`, `name()`, `metadata()`, `tag()`; `Tag`, `Exth`,
   `MobiHeader`, `IndexEntry`, `Index` become internal. Replace `Pdb::name`
   reads in KF8/MOBI with the accessor. Acceptance: `shallow-module` gone.
2. `cre-epub`: split into `parse.rs`, `resources.rs`, `chunk.rs`, `html.rs`,
   `toc.rs` + tests (the seams already exist). Add `EpubBook::manifest()` and
   `EpubBook::resource_provider()` (or `font_faces()`/`cover_key()` helpers) so
   `font_faces_in_stylesheets` and `cre_lib::epub_cover_image` stop reading
   fields. Fold `ResourceCache::entries` behind `cache_stats()`.
   Acceptance: 3 EPUB leaks gone; file < 2 000 lines.
3. `cre-book`: break `memory ↔ chunk` by moving
   `memory_available_detail`/`WIDE`/`MemoryPolicy` fully into `memory` and
   having `chunk` depend on it one way; break `resources ↔ images` by deciding
   one direction (recommended: `images → resources` only; `resources` keeps a
   bytes-level estimate helper, or the estimate moves to `images`). No behaviour
   change; budgets stay bit-identical.
4. Optionally deduplicate the MOBI/KF8 EXTH/TOC/base-CSS copies (R21) as a
   separate commit after the cycles are gone — low priority for maintainability,
   do not bundle it with structural moves.

Risk: medium — format parsing is covered by fixture tests but the cycles touch
chunk budgets that affect memory on device. Acceptance includes unchanged
`chunk_budgets` outputs for the existing test matrix.

### Phase 5 — `cre-mathml`: make `render_node` the only dispatcher

Goal: dissolve the 15-function tangle and bring the file under 2 000 lines.

Target design: a `MathRenderer` (or `Ctx` with methods) where sibling handlers
(`render_fraction`, `render_limits`, `render_fenced`, …) return a layout
fragment and never call each other; `render_node` is the single dispatch point
(`match` on element name), and shared measurement/extent logic lives on the
renderer context. This turns the 15-clique into a star and removes the repeated
"every handler knows every other handler" structure.

Acceptance: tangle gone; no `render_*` function calls a sibling `render_*`;
MathML fixture tests unchanged; file < 2 000 lines.

Risk: low-medium — MathML layout is well covered by fixtures; the move is
mechanical after the first two handlers.

### Phase 6 — `cre-paint`: split raster/glyph/image modules

Goal: split the 3 827-line `lib.rs`, fix the `PaintCache::scratch` leak, and
keep R5 (pointer-keyed image cache) on the same cleanup path.

Steps: create `paint/raster.rs`, `paint/glyphs.rs`, `paint/images.rs`,
`paint/shadows.rs`; move `PaintCache` and its scratch buffer behind methods;
keep pixel behaviour bit-identical (the pixel regression tests are the
acceptance gate). R5 itself is a correctness fix and may land separately before
or after the split.

Acceptance: file < 2 000 lines; field leak gone; pixel tests unchanged.

Risk: low.

### Phase 7 — Test-tree and crate hygiene

Goal: clear the `cre-lib/tests/` wide directory and keep test discovery sane.

Steps: group integration tests into `tests/api/`, `tests/layout/`,
`tests/render/`, `tests/fonts/`, `tests/fixtures/` with one `#[path]`-based
module tree per target (or dedicated test crates if targets get heavy). Move
`proptest-regressions` next to the tests that own them.

Acceptance: no wide directory; `cargo test --workspace` still runs the same
number of tests; runtime unchanged (report before/after).

Risk: low.

### Phase 8 — Re-baseline the ratchet

Regenerate `.deslop-please.allow`; the target end state:

| Lint | Baseline | Target |
|---|---|---|
| module-cycle | 3 | 0 |
| tangle | 2 | 0 |
| field-leak | 43 | ≤ 5, each documented as an intentional interface |
| shallow-module | 1 | 0 |
| wide-directory | 2 | 0 |
| long-file | 5 | 0 |

If a target cannot be met without changing behaviour, renegotiate that line
rather than suppressing it.

## 5. Suggested order and effort

| Phase | Depends on | Effort (rough) | User-visible risk |
|---|---|---|---|
| 0 Guardrails | — | 1 day | none |
| 1 PageTable | 0 | 2–3 days | page numbers |
| 2 Document cycle | 1 | 1–2 weeks | pagination/relayout |
| 3 cre-lua | 2 (shared types) | 1–2 weeks | Lua API |
| 4 Formats | 0 | 3–5 days | format parsing |
| 5 MathML | 0 | 2–3 days | math layout |
| 6 Paint | 0 | 2–3 days | pixels |
| 7 Tests | 2, 4 | 1–2 days | none |
| 8 Ratchet | all | 0.5 day | none |

Phases 4–6 are independent of 2–3 and can run in parallel if that helps review
load; 1 must precede 2, and 3 benefits from 2's extracted state types.

## 6. Verification strategy

- Every phase: fmt, clippy, test, `deslop-please --allow`.
- Pagination/layout phases: real-book runs with the existing `CRE_*_EPUB`
  environment switches, plus a cross-page paragraph fixture; bisect regressions
  commit by commit (per the repository's working rule).
- FFI phases: a release-build `nm` diff of exported symbols and a Lua smoke
  test that loads, renders, navigates, highlights and closes a document.
- Memory phases: `cre-lib` memory-report tests and the Kindle chunk-budget
  matrix; confirm budgets are unchanged before/after a structural commit.

## 7. Renderer boundary and engine replacement (secondary)

Current coupling, verified 2026-12-07 by tracing the call paths (import sites,
selection/word lookup, visible navigation, chunk activation):

- Only `cre-lib` names the engine crates: `blitz_dom`, `blitz_html`,
  `blitz_traits` (parse/layout), `blitz_paint` (scene recording), `parley`
  (shaping, selection, fontique) and `anyrender` (the `Scene` command list).
  `cre-lib/Cargo.toml` pins the Blitz crates at `=0.3.0-beta.6`; no other
  workspace crate depends on them (`cre-book/src/fonts.rs` mentions Blitz
  only in a comment).
- Invocation: `create_document()` (`lib.rs`) builds a `DocumentConfig` — a
  page-sized viewport (the Blitz viewport is the reader's page, not the chunk;
  `vh` units depend on it), base URL, net provider, a `parley::FontContext`
  built by `cre-lib` itself, `StyleThreading::Sequential` — then calls
  `HtmlDocument::from_html()` followed by up to five `resolve()` /
  `handle_messages()` rounds. MathML is HTML generated by the adapter's
  translator (`engine/mathml/`) and measured through the same `resolve()`.
- Pagination reads the Blitz layout tree and parley line structures:
  `pagination/page_breaks.rs` (forced breaks via `BaseDocument`),
  `geometry.rs` (line boxes from `PositionedLayoutItem::GlyphRun`),
  `dom.rs` / `paint/page_boxes.rs` (content boxes),
  `reading/xpointer.rs` (`blitz_dom::node::TextLayout` for the
  NodeId <-> text-offset maps behind XPointers).
- Selection and word lookup (`reading/text.rs`) are the densest coupling.
  `hit_test` uses `node.text_offset_at_point()` and
  `ParleySelection::word_from_point()`, keeping a character-based fallback for
  when the parley range is not contained in the heuristic one; `word_at`
  re-derives word boundaries via `Cluster`; `parley_segment_x_bounds` scans
  glyph runs for whole-line highlights (justification and hanging-advance
  corrections) and falls back to `Selection::geometry` for partial ones.
  Known Blitz/parley quirks carry in-file compensations (the U+FFFC drop in
  `page_text`, the collapsed-XPointer widening for repeated sentences).
- Visible navigation depends on `TextLayout::source_nodes()` (collected into
  `rendered_text_nodes`, `reading/xpointer.rs`): display:none text is invisible
  to snapshot-based queries for free (it never produces line boxes), but the
  raw DOM walk in `reading/navigate.rs` needs the explicit filter set, so any
  replacement engine must answer "which source nodes fed this block's inline
  layout".
- Chunk activation is a rendering cost that read-side queries pay: only one
  `ActiveChunk` exists, and `with_active_chunk()` -> `ensure_chunk()`
  (`reading/render.rs`) drops the current DOM and cached page bitmaps, then
  reparses and relayouts the target chunk. A dictionary tap on a page in
  another chunk always pays one full chunk build, even while the background
  layout pass is running (that pass keeps page metadata, not DOMs). Chunk
  sizes and that worst case come from the calibration table
  (`cre-book/src/memory.rs`): 128 B of resident layout per byte of HTML,
  chunks clamped to 64-128 KB, lazy open above 3 MB - chosen for memory
  safety, not for latency.
- `cre-paint` owns the raster backend (tiny-skia paths) and the W/K
  workarounds in
  [`blitz-beta6-workaround-review.md`](blitz-beta6-workaround-review.md) are
  the price of the current backend's gaps.

Options, briefly:

| Option | Fit | Cost/risk |
|---|---|---|
| A. Stay on Blitz, keep bumping the pin (recommended) | Highest: workarounds are already mapped per upstream version | Low; the beta.4->beta.6 review shows the migration path is known |
| B. Fork/patch Blitz for the W/K gaps | Removes repeated workarounds | Maintainer burden; tracked upstream regressions |
| C. Replace the layout engine | Only if Blitz becomes unmaintained or a blocking limitation appears | Very high: layout tree, CSS, fonts, MathML and the chunk pipeline all assume Blitz/parley semantics |

Recommendation: A, with the seam below so B/C stay open.

The seam (landed 2026-12-07 as the `engine` module in `cre-lib`; completed
as a two-crate port seam on 2026-12-08 - `cre-engine-api` plus
`cre-engine-blitz`, see `docs/ARCHITECTURE.md`, The engine seam):

- One `engine` module names every `blitz_*`, `anyrender` and `parley` item;
  every other module in `cre-lib` consumes them through `crate::engine`, so
  an engine change (or fork) starts in one file instead of a crate-wide
  import hunt. Items that are not drop-in on a swap get a small adapter in
  that module, never at the call sites.
- `cre-paint` consumes only the scene command list, never Blitz types; CI
  fails if `cre-paint` grows a Blitz dependency.
- The engine contract to document in `docs/ARCHITECTURE.md` — beyond "chunk
  HTML in, line/content boxes and scene out, no DOM types escape the module"
  it must also provide:
  1. the per-block source-node mapping (which DOM text nodes fed the inline
     layout) — visible navigation breaks without it;
  2. word boundaries and highlight geometry with the semantics
     `reading/text.rs` already compensates for (justification, hanging
     advance, RTL, CJK);
  3. stable node identity for XPointers (KOReader persists them);
  4. cost characteristics as chunk-planner inputs: resident layout bytes per
     HTML byte and chunk parse/layout latency, which set the chunk size and
     the worst-case lookup latency respectively.

- Separately replaceable behind the scene command list: the `cre-paint`
  raster backend (tiny-skia, optional vello-cpu). The W/K workaround
  inventory is per upstream Blitz version, not per backend.

Status after the port work (Phase 7 then executed the split): the API crate
exposes the four ports
(`LayoutEngine`, `DomRead`/`DomNode`, `InlineRead`, `TextQuery`) and
engine-neutral values (`NodeKey`, `Tag`, `AttrName`, `DomRect`,
`InlineLine`, `TextPiece`, `LayoutRequest`, `PaintRequest`), with the Blitz
adapter as the only implementation. Engine-independent contracts cover the
XPointer/position round trips, line table, word highlight, hidden text and
document lifecycle, and a test-only fixed-width engine
(`testing/text_only.rs`) runs the same contracts and found no Blitz-shaped
leak. Two items stay deferred with recorded revisit conditions
(`docs/ARCHITECTURE.md`): D1 (`FontHandle = Arc<FontContext>`, fonts bind to
parley) and D2 (one engine module inside `cre-lib`; a crate split is Phase 7
of the port plan).


This keeps the ability to replace the engine without pretending a migration is
planned. If Blitz is ever swapped, the candidates and the workarounds inventory
would be re-evaluated in a separate ADR.

## 8. Risks, mitigations, non-goals

Risks: pagination behaviour drift (mitigate with real-book bisects and
pure-move commits); Lua ABI breakage (symbol diff + smoke tests); memory budget
drift on Kindle (budget matrix, no numeric changes in structural commits);
review fatigue from a large diff (phase-sized PRs, one concern per commit).

Non-goals: engine migration; implementing the remaining TODO API stubs;
performance work beyond what falls out of the structural moves; renaming public
crate APIs without necessity.

## 9. Questions for review

1. Phase order: is breaking the `Document` cycle before the `cre-lua` split
   acceptable, given the Lua module is the largest single leak cluster? (The
   reverse order is possible but `cre-lua` would then be restructured twice.)
2. `PageTable` interface: is a borrowed `PageView` acceptable, or should
   navigation/search keep copyable page metadata to avoid borrow friction?
3. `cre-pdb`: is hiding `Tag`/`Exth`/`MobiHeader` acceptable, or does the
   KINDLE tooling or debugging rely on them?
4. Is the "one engine module inside cre-lib" seam enough for the reviewer, or
   should it be a separate `cre-engine` crate from the start?
   **Answered 2026-12-08**: initially one engine module inside `cre-lib`;
   the user then directed the full split, so `cre-engine-api` and
   `cre-engine-blitz` now exist and `cre-lib` selects the adapter through the
   `engine-blitz` feature (D2 resolved).
5. Which phases should be committed directly to `main` (small, mechanical) and
   which need a review branch?

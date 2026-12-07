# cre-rust Rendering Engine Replaceability: Implementation Plan (Behaviour- and Performance-Preserving)

Baseline: `main @ 0abacc8` (includes `52eb9d4`, the engine import consolidation). Executor: a local AI coding agent. Reviewer: Yifei. This is the full English version of the plan, with Yifei's four decisions folded in.

## Decisions already made, and what they change

- **D1 — Parley and fonts are deferred.** Font handling stays exactly as it is today: `FontContext` construction, `support/font_support.rs`, and the `fontique` types (`Collection`, `CollectionOptions`, `SourceCache`, `FamilyId`, `GenericFamily`, `Blob`, `FontData`). No `FontRegistry` abstraction is introduced now. Parley remains a named dependency of the `engine` module in `cre-lib`. Consequences: (a) the new `LayoutEngine` port carries a type alias `FontHandle = Arc<FontContext>` as a known, tracked leak; (b) the coupling metrics use a "D1 allowlist" of files that may keep font-related symbols; (c) Phase 4 still moves word / selection / highlight logic (parley `Selection`, `Cluster`) behind `TextQuery`, but the Blitz implementation of that port lives inside the engine module, where naming parley is allowed. Assumption to confirm: if you meant that Phase 4 should also be deferred, say so and it moves to the deferred list.
- **D2 — Do not split crates for now.** The former Phase 7 is removed from the plan (see "Phase 7: Deferred"). The Blitz adapter lives in `cre-lib/src/engine/blitz/`. The CI `cargo tree` checks stay as they are today.
- **D3 — Blitz-defect HTML rewrites become engine-specific.** Rewrites that exist only to work around Blitz gaps move into engine-specific preprocessing hooks (Phase 5). Rewrites driven by user settings stay in the upper layer.
- **D4 — Release builds already enable LTO.** Cross-crate inlining is therefore not a plan item, and the "should we turn on LTO" decision disappears. Phase 0 must still record the effective release settings (the workspace `Cargo.toml` only shows `panic = "unwind"`, so capture the real `lto`, `codegen-units`, `opt-level` and `RUSTFLAGS` from the build scripts and CI). Any change to them is out of scope.

## 0. Goal, what "unchanged" means, and a correction to my previous suggestion

**Goal**: upgrade Blitz / parley from "imports are consolidated" to "isolated behind ports (traits)". Replacing the engine later then means adding one adapter and changing one type alias, without touching the upper layers.

**On "behaviour and performance unchanged"**: this cannot be proven mathematically. The plan secures it with three empirical gates:

1. A golden master (characterization test suite) that must stay byte-for-byte identical, which shows behaviour is unchanged.
2. Performance, memory and size baselines that every phase is compared against, which shows cost is unchanged.
3. Zero-cost-abstraction rules (static dispatch, no new allocations, no change to data-structure sizes), which rule out regressions by design.

**Correction**: the `LayoutSnapshot` I mentioned earlier (copying a read-only snapshot after layout) should **not** be built. The DOM already stays resident inside `ActiveChunk`; a second copy would raise memory use on a 256 MB Kindle and break the "performance unchanged" requirement. Use **borrowed query ports** instead: zero-copy, statically dispatched through generics, with the data still living in the engine's DOM.

**Facts about the current state** (confirmed by reading the code):

- `engine/mod.rs` consists only of `pub(crate) use blitz_*/parley::*/anyrender::*`; the types flow unchanged into the upper layers.
- `LineBox.node_id`, `ActiveChunk { doc: HtmlDocument, image_nodes: Vec<NodeId>, rendered_text_nodes: HashSet<NodeId> }` and the line table (node id + byte offset + page, 24 B per entry on 64-bit) all store Blitz's `NodeId`.
- `NodeId` appears about 107 times in `reading/xpointer.rs`; direct access such as `root.with(id).element_data()` is spread across `dom.rs`, `page_boxes.rs`, `page_breaks.rs` and `navigate.rs`.
- `reading/text.rs` uses parley's `Selection` / `Cluster` directly; `reading/render.rs` calls `Scene::default()` and `paint_scene(...)` directly.
- `cre-paint` depends only on `anyrender` (the `Scene` command list), which is already a neutral painting IR. This can be reused as is.
- I had no Rust toolchain, so none of this was compiled. Wherever the plan says "read first", the agent must read the code before changing it; I did not verify those spots line by line.

## 1. Engineering principles and how this plan applies them

| Principle | Application in this plan |
| --- | --- |
| Fowler refactoring: small steps, behaviour preserved | Every commit performs one mechanical transformation; never mixed with bug fixes or logic changes |
| Feathers characterization tests | Freeze current behaviour first (the Phase 0 golden master), then change code |
| Parnas information hiding | Engine quirk compensations (the Blitz/parley workaround inventory, W/K items) stay inside the adapter; upper layers only see the contract |
| Dependency inversion / ports and adapters | Traits are defined by upper-layer semantics (the four contract items in `REFACTOR_PLAN.md` §7), not copied from the Blitz API shape |
| Interface segregation | Several small traits (`DomRead`, `InlineRead`, `TextQuery`, `LayoutEngine`, `ResourceLoader`), no all-in-one trait |
| Liskov / contract tests | Any implementation must pass the same contract tests; `TextOnlyEngine` serves as the second implementation |
| Open-closed | Adding an engine does not change upper-layer code |
| Branch by abstraction / strangler | Old and new coexist, migrate file by file; each step compiles, tests and can be rolled back |
| Zero-cost abstraction | Generics / associated types / type aliases; no `dyn`, no `Box`, no new allocations or copies on hot paths |
| Measurement-driven | Every phase is compared against the Phase 0 baseline; exceeding a threshold means rollback |

## 2. Hard constraints (rules the local AI must not break)

- **C1** One commit does one thing. Commit message `refactor(engine-port): ...`. No behaviour change.
- **C2** Never modify the assertions or expected values of any existing test, and never update golden files (except when generating them in Phase 0). A golden mismatch means roll back, not edit the golden.
- **C3** No `dyn Trait`, no `Box<dyn>`, no new `Rc`/`Arc`, no new `Vec`/`String` allocations on hot paths, no new dependencies.
- **C4** Do not change data-structure sizes: line table entries stay 24 B (64-bit) / 16 B (32-bit). `NodeKey` must be `#[repr(transparent)]` and carry a compile-time assertion that it has the same size as `NodeId`.
- **C5** Do not change versions in `Cargo.lock`; Blitz stays pinned at `=0.3.0-beta.6`.
- **C6** Do not change iteration order or floating-point operation order (no `f32` to `f64`, no reordering), and do not change the call order of the HTML preprocessing pipeline.
- **C7** Every step must pass gates G1–G6 before it is committed. A failed gate means `git restore` and a smaller step, not "patch it and carry on".
- **C8** Do not add `pub` exports of Blitz types, do not add `#[allow(...)]`, and do not add entries to `.deslop-please.allow`.
- **C9** When you hit a coupling point this plan does not cover: stop, write the problem into `docs/ENGINE_PORT_NOTES.md`, and wait for a human decision. Do not invent a design.
- **C10** (from D1) Do not touch font / parley-font code: `FontContext` construction, `support/font_support.rs`, `fontique` types. They stay as they are.
- **C11** (from D4) Do not change release-profile settings (`lto`, `codegen-units`, `opt-level`, `RUSTFLAGS`).

## 3. Gates

- **G1** `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`.
- **G2** `cargo test --workspace` (baseline: 327 passing; the count may only grow).
- **G3** Golden master test, byte-for-byte identical.
- **G4** `cargo check --workspace --target armv7-unknown-linux-gnueabihf`, and `deslop-please --allow .deslop-please.allow` reports 0 diagnostics.
- **G5** Performance and memory compared with the Phase 0 baseline: open+layout median at most +1%; single-page render at most +1%; `hit_test` / `word_at` p50 at most +2%; the `memory_report` resident-byte breakdown must be **exactly equal** (data-structure sizes do not change, so it must match).
- **G6** armv7 release `libkoreader-cre.so` size at most +16 KiB versus baseline (with no crate split, the expected delta is about 0), and the exported symbol set from `nm -D` is unchanged (Lua ABI).
- **G7** (at the end of every phase) The coupling metrics from `scripts/engine_seam_metrics.sh` may only go down, never up.

G5/G6 need not run on every commit, but they must run at the end of every phase and on any commit that touches a hot path (Phases 2–5).

## Phase 0: Safety net (no product code changes)

### 0.1 Golden master harness

Add `crates/cre-lib/tests/golden/` (or `examples/golden_dump.rs`). For a corpus and a set of settings, serialize observable behaviour into stably sorted JSON Lines stored under `tests/golden/*.jsonl`. For large outputs store hashes plus a little plain text, and on failure print the first differing position.

- **Corpus**: the existing `tests/fixtures/*` (19 files) plus at least 8 books from `fixtures/koreader-test-data`, covering CJK, MathML, SVG covers, picture pages / comics, MOBI/KF8, FB2, Markdown, and a large book that triggers chunking and lazy open.
- **Settings matrix**: defaults; larger font size; different margins; `embedded_styles` off; and one configuration with an artificially small chunk size (to guarantee chunk activation happens).
- **What to record**:
  - total page count, the start XPointer of every page, TOC entry to page number mapping;
  - a hash of the line table (block, byte offset, page);
  - a SHA-256 of each page bitmap (the first N pages plus sampled pages with a fixed seed, including pages on chunk boundaries);
  - interaction samples: for each page take a few fixed points (middle of the first line, middle of the last line, page edge) and record `hit_test`, `word_at`, selection highlight rectangles, `page_text`, visible navigation next/prev, a fixed keyword search, and XPointer round trips. Record every `f32` with `to_bits()` and compare bit for bit.
- **Engine-neutral view first**: XPointers, page numbers, text, rectangles and bitmap hashes form the "contract view", which any future engine should also try to match. Anything containing `NodeId` values (the line table hash) goes into a separate `blitz-only` block; from Phase 1 on it only has to stay unchanged under the Blitz implementation.
- **Determinism self-check**: generate three times on the same commit; the results must be identical. If not, first find the source of nondeterminism (threads, HashMap order, time) and normalize it inside the harness. **Do not change product code.**
- **Font isolation**: use only the bundled fonts in `tests/fonts`. Note that `cre-lib/Cargo.toml` enables `system-fonts` for `resvg`; the harness must avoid reading system fonts, otherwise golden files will differ from machine to machine.
- `UPDATE_GOLDEN` must never be allowed in CI.

### 0.2 Performance, memory and size baseline

Add `scripts/engine_baseline.sh` and `docs/ENGINE_BASELINE.md`. Run every item at least 7 times, record the median plus min/max, the rustc version, the CPU and the command line:

- open + layout: use the phase timings printed with `CRE_LAYOUT_PROFILE=1`; peak RSS via `/usr/bin/time -v`;
- the resident-byte breakdown from `support/memory_report.rs` and `document/query.rs`;
- micro-benchmarks (`#[ignore]` tests or criterion): (1) line collection in `geometry.rs`; (2) XPointer generation and parsing; (3) `hit_test` / `word_at`; (4) single-page render (`paint_scene` plus rasterization);
- the size of the armv7 release `.so`, and the `nm -D` exported-symbol list;
- **the effective release profile** (D4): the real `lto`, `codegen-units`, `opt-level` and `RUSTFLAGS` as used by the build scripts and CI.

Performance is only compared on the same machine with the same toolchain.

### 0.3 Coupling metrics

Add `scripts/engine_seam_metrics.sh` that outputs:

- (a) per-file counts, in modules outside `engine/`, of `NodeId`, `BaseDocument`, `HtmlDocument`, `TextLayout`, `Node` (word-bounded), `ParleySelection`, `Cluster`, `PositionedLayoutItem`, `Cursor`, `Scene`, `paint_scene`;
- (b) the number of `into_engine()` calls (only exists after Phase 1);
- (c) a separate count of font-related symbols in the **D1 allowlist** files. From my grep, the candidate list is `support/font_support.rs`, `net.rs`, `document/open.rs`, `paint/svg.rs`, `layout.rs` and `lib.rs` (font context construction). The agent must verify this list in Phase 0 and commit it; files outside it may not gain font symbols.

Starting-point reference: `xpointer.rs` about 107, `dom.rs` about 26, `mathml.rs` 18, `font_support.rs` 16, `page_boxes.rs` 15. In CI this becomes a "may only go down" ratchet.

**Phase 0 exit criteria**: the golden master passes on main and is stable across 3 runs; baselines and metrics are committed.

## Phase 1: Engine-neutral value types (`NodeKey`)

**Read first**: the definition of `NodeId` in `blitz-dom 0.3.0-beta.6` (it has `from_u64`; confirm the underlying type, the `Ord`/`Hash` semantics, and whether `as_u64` exists). The inner type of `NodeKey` must have the same size and the same ordering.

1. Add `cre-lib/src/model/ids.rs`:

```rust
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub(crate) struct NodeKey(u64); // inner type follows NodeId's real representation
```

2. Conversion functions live only inside `engine/`: `NodeKey::from_engine(NodeId)` and `NodeKey::into_engine(self)`. `into_engine` is temporarily `pub(crate)`; **the number of its call sites is the work list for later phases**, so count it in the metrics.
3. Add a compile-time assertion inside `engine/`:

```rust
const _: () = assert!(
    core::mem::size_of::<NodeKey>() == core::mem::size_of::<NodeId>()
        && core::mem::align_of::<NodeKey>() == core::mem::align_of::<NodeId>()
);
```

4. Migration order, one commit per step, driven by the compiler: `LineBox.node_id / source_element_id`, then `ActiveChunk.image_nodes / rendered_text_nodes`, then the HashMap keys in `TextMapCache / LayoutTextMap`, then `line_indices` and the anchor maps in `document/mod.rs`, then the page table. Where code touches the Blitz API, add a temporary `.into_engine()` / `from_engine`.
5. Three more things to grep before deciding anything, keeping the original numeric types: `Point` (the type used by `active.doc.set_viewport_scroll(Point{..})`), `QualName / LocalName / local_name!`, and every `.name.local` comparison. Turn tag comparisons into a neutral enum `Tag` (only the tags actually used). In the adapter use `match tag { Tag::Img => name.local == local_name!("img"), .. }`, so it remains an atom pointer comparison and does not degrade into string comparison.
6. Confirm that `NodeId` is never written to disk or exposed to Lua (an XPointer is a structural path and should not contain it, but the agent must grep to confirm).

**Exit criteria**: G1–G7 all pass; line table entry size unchanged; the `into_engine` count is recorded as baseline N0.

## Phase 2: Read-only DOM port (`DomRead`)

**Design point**: the current code uses `root.with(id)` to get a `&Node` and then accesses it many times. The port must keep this "handle" shape; otherwise every access costs an extra key-to-node index lookup and hot paths get slower. So use a GAT handle rather than an interface of "`NodeKey` plus a query per call":

```rust
pub(crate) trait DomRead {
    type Node<'a>: DomNode<'a> where Self: 'a;
    fn root(&self) -> Self::Node<'_>;
    fn node(&self, key: NodeKey) -> Self::Node<'_>;
}

pub(crate) trait DomNode<'a>: Copy {
    fn key(self) -> NodeKey;
    fn parent(self) -> Option<Self>;
    fn children(self) -> impl Iterator<Item = Self> + 'a; // no Box, no collect
    fn is_element(self) -> bool;
    fn is_tag(self, tag: Tag) -> bool;
    fn attr(self, name: AttrName) -> Option<&'a str>;
    fn text(self) -> Option<&'a str>;
    fn is_anonymous(self) -> bool;
    fn outer_html(self) -> String;
}
```

The adapter `BlitzNode<'a>(&'a blitz_dom::Node)` is a thin `Copy` wrapper with the same number of pointer hops as today. Returning `impl Iterator` means the trait is not dyn-compatible, which is exactly what we want (static dispatch). The exact method set follows the usages the agent actually finds: **implement only what is used, no more and no less**.

**Migration order** (one PR per file, simple to complex):

1. `dom.rs`
2. `paint/page_boxes.rs` (`node_attr`)
3. `pagination/page_breaks.rs` (forced breaks, uses `BaseDocument`)
4. `document/mod.rs` (`collect_anchor_maps`, `page_for_node`)
5. `reading/navigate.rs`
6. The DOM-walking part of `reading/xpointer.rs`: `path_to_node`, `resolve_*_position`, `nearest_real_element_id`, `first_direct_text_node`, `text_index_for_node` and similar. Leave `LayoutTextMap::new(root, inline_layout)` alone for now; it belongs to Phase 3.

Function signatures change from `fn f(root: &Node, ..)` to `fn f<N: DomNode<'a>>(root: N, ..)`. There is exactly one implementation, so each function is monomorphized only once.

**Performance verification**: focus on the micro-benchmarks for XPointer parsing/generation and line collection; compare monomorphized line counts with `cargo llvm-lines`; when a regression is suspected, spot-check the key functions with `cargo asm`. If there is a small regression, add `#[inline(always)]` to the adapter's small methods; do not change logic.

**Exit criteria**: G1–G7 all pass; in the five files above (excluding `LayoutTextMap::new`), the number of occurrences of `Node` / `element_data` / `text_data` in modules outside `engine/` is 0.

## Phase 3: Read-only inline-layout port (`InlineRead`)

**Purpose**: move the reading of `inline_layout_data`, `TextLayout`, `PositionedLayoutItem::GlyphRun`, `inline_box.id` and `source_nodes()` into the adapter.

**Read first**: `geometry.rs` (line collection, including the `CRE_LAYOUT_PROFILE` timing), roughly lines 100–260 of `reading/xpointer.rs` (`LayoutTextMap::new` and `TextMapCache`), `paint/ink.rs`, and `line_text_from_root` in `dom.rs`.

**Design principle**: the port returns primitives, never parley types. Sketch (the fields follow what the agent actually finds in use: **list what is used, nothing more**, and keep every `f32` as is):

```rust
pub(crate) trait InlineRead: DomRead {
    fn inline_text<'a>(&'a self, block: NodeKey) -> Option<&'a str>;
    fn text_pieces(&self, block: NodeKey) -> impl Iterator<Item = Piece> + '_; // Piece{ range, node: NodeKey, kind }
    fn lines(&self, block: NodeKey) -> impl Iterator<Item = InlineLine> + '_;  // text range + box geometry + ink metrics
    fn source_nodes(&self, block: NodeKey) -> impl Iterator<Item = NodeKey> + '_;
}
```

Steps:

1. Split `LayoutTextMap::new(root, inline_layout)` in two: the adapter provides `text_pieces`; neutral code builds the map from the pieces, depending only on `NodeKey` and `Range<usize>`. Conversions such as `NodeId::from_u64(inline_box.id)` move into the adapter.
2. Line collection in `geometry.rs`: the adapter produces an `InlineLine` iterator and the upper layer keeps constructing `LineBox`.
3. Collection of `rendered_text_nodes` goes through `source_nodes`. This is contract item 1: visible navigation depends on knowing which source nodes took part in a block's inline layout.

**Performance red line**: line collection is the hot path that runs after every chunk layout. Iterators must be lazy with no intermediate `Vec` (unless the current code already collects first), and the G5 `geometry` micro-benchmark must not regress.

**Verification**: the line-table hash, `page_text` and TOC page numbers in the golden master.

## Phase 4: Text interaction port (`TextQuery`, the densest part, on its own branch)

**Read first**: all of `reading/text.rs` (about 1200 lines) and `docs/blitz-beta6-workaround-review.md`.

**Classification rule** (register every function in `docs/ENGINE_PORT_NOTES.md`):

- If another engine would **still need** this logic, it stays in the upper layer (semantics).
- If it exists **only to compensate** for a Blitz/parley defect (`word_from_point`, `Cluster` word boundaries, the justification / hanging-advance corrections in `parley_segment_x_bounds`, the `Selection::geometry` fallback, the `U+FFFC` drop, and so on), it goes into the adapter, tagged with the matching W/K number.

Port shape (sketch):

```rust
pub(crate) trait TextQuery: InlineRead {
    fn hit_test(&self, block: NodeKey, x: f32, y: f32) -> Option<TextHit>;
    fn word_range(&self, block: NodeKey, byte: usize) -> Option<core::ops::Range<usize>>;
    fn highlight_rects(&self, block: NodeKey, range: core::ops::Range<usize>, out: &mut Vec<Rect>);
}
```

`out: &mut Vec<Rect>` keeps the existing buffer-reuse behaviour and adds no allocation.

**Migration granularity**: one commit per function, in two steps: (1) move the function body **as is** into `engine/blitz/text_query.rs` (a pure move) and switch the upper layer to call through the trait; (2) if needed, neutralize it in a separate commit afterwards. **Never change logic while moving.**

**Verification**: the interaction samples in the golden master (the `f32` bit patterns of `hit_test` / `word_at` / highlight rectangles) are the main safeguard. Before starting Phase 4, take one additional, denser sampling on top of Phase 0 (5 points per line plus every word boundary), regenerate and commit the golden files first, and only then touch code.

## Phase 5: `LayoutEngine` port (lifecycle, painting, resources)

**Read first**: `create_document()` in `lib.rs` (about lines 675–780), `reading/render.rs`, `document/layout_pass.rs`, `net.rs`, `mathml.rs`, `paint/svg.rs`.

1. **Creation**: move `create_document` into the adapter. Input is a neutral `LayoutRequest{html, base_url, options, margins}` plus resources and the font handle; output is `E::Doc`. The stabilization procedure of `resolve()` / `handle_messages()` (up to 5 rounds) is wrapped as the adapter-internal `settle()`.
2. **HTML preprocessing pipeline** (`strip_author_styles`, `strip_multi_column_styles`, `widen_table_cell_widths`, `inline_borders_become_blocks`, `move_table_captions`, `rewrite_ruby`, `font_size_attributes_become_styles`, `absolute_font_size_keywords_become_px`, and so on):
   - **The order is significant and must not change.**
   - Per D3, classify each step: rewrites that exist because of a **user setting** (for example `embedded_styles_enabled`) stay in the upper layer; rewrites that exist because of a **Blitz defect** (Blitz has no ruby box; multi-column layout is broken) move into the engine-specific preprocessing hook.
   - This phase only **classifies and relocates**: the call order and the byte-for-byte inputs and outputs stay identical.
3. **Painting**: merge `paint_scene(scene, doc, scale, w, h, ox, oy)`, `set_viewport_scroll(Point)` and `collect_placed_images(doc, image_nodes, ...)` into `fn paint(&mut self, req: PaintRequest, scene: &mut Scene)`. `Scene` (anyrender) stays as the neutral IR; `cre-paint` already depends only on it.
4. **Resources**: `NetProvider / NetHandler / Request / Bytes` in `net.rs` come from `blitz_traits`. Read first, then decide: keep the resource-provider logic in `cre-lib` and leave only the `blitz_traits` adaptation inside `engine/`.
5. **Fonts (D1: deferred)**: do not introduce `FontRegistry`. `LayoutRequest` carries the existing handle through an alias `pub(crate) type FontHandle = Arc<FontContext>;` defined in the engine module. This is a known leak, tracked in the metrics (the D1 allowlist) and in `ENGINE_PORT_NOTES.md` as the first item to remove when the font work is picked up. `FontContext` construction and `support/font_support.rs` stay as they are (C10).
6. **Type selection**: do not spread a generic parameter into `Document` or `cre-lua`; use a type alias instead:

```rust
pub(crate) type ActiveEngine = engine::blitz::BlitzEngine;
// ActiveChunk { doc: <ActiveEngine as LayoutEngine>::Doc, .. }
```

Select the alias with a Cargo feature `engine-blitz` (on by default). A feature only means "choose one"; guard against multiple selection with `compile_error!` so features do not take on additive semantics. 7. **MathML** (about 6 call sites in `mathml.rs`): `cre-mathml` generates HTML and measures it through the same `resolve()`; route this through a measurement entry point on `LayoutEngine`. Read `paint/svg.rs` first and decide there as well.

**Verification**: all gates, especially open+layout and single-page render in G5, and the `memory_report` resident bytes must be exactly equal (the layout of `ActiveChunk` is unchanged).

## Phase 6: Contract tests and `TextOnlyEngine`

1. Wrap the engine-independent parts of `tests/api`, `tests/layout` and `tests/render` as `fn contract_*<E: LayoutEngine>()`, instantiated once for Blitz. **Do not change assertion values**; only extract the generic shell.
2. Add `TextOnlyEngine` (test-only, in `dev-dependencies` / `tests/support/`): plain text with fixed character width and line height, implementing the minimum semantics of every trait. Make it pass the engine-independent contract:
   - position round trip (pos → page → pos) and XPointer round trip;
   - `source_nodes` filtering of hidden text;
   - line-table monotonicity;
   - a `hit_test` result lands inside the corresponding highlight rectangle;
   - `Document` lifecycle (open, relayout after a settings change, close).
3. **A method that cannot be written for it means the trait leaked a Blitz assumption.** Record it in `ENGINE_PORT_NOTES.md` and go back to the relevant phase to revise the trait. A trait revision must be its own commit and must re-run the golden master.
4. `TextOnlyEngine` only proves that the abstraction holds; it never ships in production code.

**Natural stopping point**: after Phase 6 you already have most of the replaceability benefit. With D2 decided, the plan continues only with the documentation and guard-rail work in Phase 8.

## Phase 7: Deferred (not in scope, per D2)

This phase is intentionally **not** part of the work now. It is kept here so that nothing is lost if you pick it up later, for instance when a second engine becomes a real candidate.

- `cre-engine-api`: neutral types and traits (`NodeKey`, `Rect`, `TextHit`, `DomRead`, `InlineRead`, `TextQuery`, `LayoutEngine`), with no dependency on blitz / parley (`anyrender::Scene` is the exception).
- `cre-engine-blitz`: the adapter, and the **only** crate that depends on `blitz-*`.
- `cre-lib` depends on the api crate and pulls in `cre-engine-blitz` through the optional feature `engine-blitz`; `cre-lua` needs no change.
- The CI `cargo tree` checks would be updated accordingly: only `cre-engine-blitz` may depend on `blitz-*`, and `cre-lib` may not depend directly on any engine crate.
- Performance note (revised by D4): LTO is already on in release builds, so the earlier worry that non-generic adapter functions cannot inline across crates is much smaller. Even so, a split would have to re-run G5/G6 before and after, and any further profile change remains a separate decision.
- Prerequisite: the D1 font work should be done first (or the font handle would stay a leak in the api crate).

## Phase 8: Documentation and guard rails

- Rewrite "The engine seam" in `docs/ARCHITECTURE.md`: the list of ports, which types are neutral, what the adapter is responsible for, and a checklist for "how to add an engine". Update `REFACTOR_PLAN.md` §7, and answer §9 question 4 as: one engine module inside `cre-lib` is enough for now; a separate crate is deferred (D2).
- Record the deferrals explicitly: the D1 leak (`FontHandle`, the D1 allowlist files) and the D2 crate split, each with the condition under which it should be revisited.
- CI additions: the `engine_seam_metrics.sh` rule "zero Blitz / parley symbols in modules outside `engine/`, except the D1 allowlist"; a grep that forbids `dyn`-style use of the engine traits (for example `dyn LayoutEngine`); and `size_of` assertion tests (`NodeKey`, line table entry). The existing `cargo tree` checks stay.
- `deslop-please` stays at 0 diagnostics. If a new trait is flagged as `shallow-module`, **do not add an allow entry**: merge related methods or report it to a human.

## Workflow for the local AI (one loop per step)

1. Read the relevant plan entry and source files, list the files and symbols that will change, and write them to `docs/ENGINE_PORT_PROGRESS.md`.
2. Make **one** mechanical transformation.
3. Compile, and fix every call site the compiler points out.
4. Run G1–G4, then the G3 golden master.
5. Run G5/G6 when a hot path is touched and at the end of each phase.
6. Commit, and record in the progress file what was done, the measured values and open questions.
7. If any gate fails: `git restore` and retry with a smaller step. **If the same step fails twice in a row, stop**, write the symptoms to `ENGINE_PORT_NOTES.md`, and wait for a human.

**Prompt template** (hand this to the agent each time):

```text
You are working in the cre-rust repository, executing <Phase X.Y> of the engine port plan.
Obey hard constraints C1-C11. This change does only: <one sentence>.
Steps: first read <file list> and list the symbols you will change; make only this one
mechanical transformation; commit only after G1-G4 and the golden master pass, with the
message refactor(engine-port): <...>.
Do not modify any test assertion or golden file; do not introduce dyn / Box / new
dependencies / new allocations; do not touch font or parley-font code; do not change
the release profile.
If you meet a situation the plan does not cover, stop and write it to
docs/ENGINE_PORT_NOTES.md.
When done, report: files changed, gate results, and the change in the coupling metrics.
```

## Risks and mitigations

| Risk | Mitigation |
| --- | --- |
| The golden files themselves are unstable (threads, HashMap order, system fonts) | 3-run stability self-check; fixed bundled fonts; normalize inside the harness, never change product code |
| Traits copy the Blitz shape and only turn out unsuitable when an engine is replaced | Use the four contract items of REFACTOR\_PLAN §7 as the reference; the Phase 6 `TextOnlyEngine` exposes leaks |
| Iterators / generics cause hot-path regressions | Micro-benchmarks, `cargo asm` spot checks, `#[inline(always)]`; no intermediate `Vec` |
| Monomorphization bloat and larger size | Each trait has exactly one production implementation; the G6 size gate; `cargo llvm-lines` |
| `NodeId` values are persisted or exposed to Lua | Grep to confirm in Phase 1; compare the `nm -D` symbol set |
| Lua ABI changes | The G6 exported-symbol comparison; no public FFI signature changes |
| Moving code while sneaking in logic changes | C1/C2; keep pure moves and neutralization in separate commits |
| The parley / font leak (D1) grows unnoticed | The D1 allowlist in the metrics ratchet; `FontHandle` tracked in `ENGINE_PORT_NOTES.md` |
| Over-engineering | Natural stopping point at Phase 6; the crate split stays deferred (D2) |

## Rough effort (with AI assistance, for scheduling only)

Phase 0: 1–2 days; Phase 1: 0.5–1 day; Phase 2: 2–3 days; Phase 3: 1–2 days; Phase 4: 2–3 days; Phase 5: 2–3 days; Phase 6: 1–2 days; Phase 8: 0.5 day. Phase 7 is deferred and not scheduled.

## Decisions: resolved and still open

**Resolved**

1. **D1**: parley / fonts are deferred; `FontHandle = Arc<FontContext>` is the tracked leak. (Assumption to confirm: Phase 4 still proceeds, with the Blitz `TextQuery` implementation inside the engine module.)
2. **D2**: no crate split now; Phase 7 is deferred.
3. **D3**: Blitz-defect HTML rewrites are classified as engine-specific preprocessing hooks.
4. **D4**: LTO is already on in release builds; record the effective profile in the baseline and do not change it.

**Still open**

- None blocking. The one point to confirm is the D1 scope assumption above (whether `TextQuery` in Phase 4 proceeds now).

# Adding a layout engine

This guide is the reference for replacing or forking the layout engine.
It assumes the Phase 0-8 engine-port work (commit `4cac680`) has landed:
the neutral ports live in `cre-engine-api`, the Blitz implementation in
`cre-engine-blitz`, and `cre-lib` selects one adapter through a Cargo
feature. Nothing in this document touches the Blitz workarounds
themselves; those are listed in `blitz-beta6-workaround-review.md`.

The goal of the ports is that an adapter crate is the **only** code a
new engine needs. No layout, pagination, reading, rendering or document
code should change. If a contract in the list cannot be expressed for an
engine, that is a port leak: record it in `ENGINE_PORT_NOTES.md` and
change the trait in its own commit (with the golden master re-run), not
by adding engine types to shared code.

Contents:

1. Architecture and selection
2. The ports, function by function
3. Implicit contracts
4. Repository changes (files to add and edit)
5. Verification
6. Reference implementations
7. Checklist

---

## 1. Architecture and selection

| crate | role | engine dependencies |
| --- | --- | --- |
| `cre-engine-api` | all neutral types and traits | none (`anyrender`'s `Scene` is the shared paint interface) |
| `cre-engine-blitz` | the Blitz adapter | the only crate with `blitz-*` / `parley` |
| `cre-lib` | upper layers; `src/engine/mod.rs` re-exports the API and selects `ActiveEngine` | none directly |

The upper layers name exactly these aliases from `cre-lib/src/engine/mod.rs`:

```rust
pub(crate) use cre_engine_blitz::BlitzEngine as ActiveEngine;
pub(crate) type EngineDoc = <ActiveEngine as LayoutEngine>::Doc;
pub(crate) type EngineFonts = <ActiveEngine as LayoutEngine>::Fonts;
```

`ActiveChunk` holds an `EngineDoc`; layout workers hold an `EngineFonts`;
render calls `<ActiveEngine as LayoutEngine>::{create,settle,scroll,paint}`.
The default feature is `engine-blitz`; selecting another engine means
building `cre-lib` with `--no-default-features --features engine-<name>`
(or changing the default). Features are additive, so the one-of-one
`compile_error!` guard in `engine/mod.rs` must be extended for every new
engine; section 4 shows the pattern.

Adjacent crates the API borrows (deliberately, they are not engine types):
`cre_book::ResourceSource` and `cre_paint::PlacedImage` in the paint
request, and `anyrender`'s `Scene`.

---

## 2. The ports, function by function

Paths below are relative to `crates/cre-engine-api/src/`.

### 2.1 `NodeKey` (`ids.rs`)

```rust
pub struct NodeKey(u64);          // repr(transparent)
pub const fn from_raw(raw: u64) -> NodeKey;
pub const fn as_raw(self) -> u64;
```

The engine's stable node identity. The adapter creates keys (from its own
node ids) and converts them back inside its own crate; the upper layers
only store, sort, hash and compare them.

Implicit contracts:

- **Stable within one `Doc`.** The line table, page table, XPointer maps
  and visible-navigation sets store it; a key must keep naming the same
  node for the document's whole life.
- **Unique per document.** Two nodes may not share a key.
- **Ordering must reflect creation/document order.** `Ord` sorts slot
  index first (low 32 bits), version second (high 32 bits), which roughly
  follows creation order. `reading/xpointer.rs` compares positions by
  node order, and `LineBox`/page lookups rely on document order being
  monotone. A different packing is fine only if this holds; the Blitz
  adapter asserts size/alignment against `NodeId` in
  `cre-engine-blitz/src/ids_ext.rs`.
- `Hash` and `Eq` must be consistent with `Ord` equality.

### 2.2 DOM read port (`dom_port.rs`)

```rust
pub trait DomRead {
    type Node<'a>: DomNode<'a> where Self: 'a;

    fn root(&self) -> Self::Node<'_>;
    fn node(&self, key: NodeKey) -> Self::Node<'_>;
    fn client_rect(&self, key: NodeKey) -> Option<DomRect>;
    fn client_rects(&self, key: NodeKey) -> Vec<DomRect>;
    fn parse_selector(&self, text: &str) -> Option<SelectorHandle>;
}
```

| method | called by | contract |
| --- | --- | --- |
| `root` | `find_body_id`, `element_position_for_page`, contracts | the root **element** (`<html>`), not a document handle. |
| `node(key)` | every DOM read | resolves a key produced by this document. Must be cheap: the caller does one `node()` and then several field reads; a per-read lookup would make layout quadratic. Behaviour for a stale/foreign key is undefined; do not panic in release code paths that never produce such keys. |
| `client_rect` | XPointer element pages, `first_rect_after`, page mapping | the element's border box in chunk CSS pixels **in the engine's current scroll state** (see 3.4); `None` when the element has no layout box (e.g. `<a id>` with no content). |
| `client_rects` | content boxes, page boxes (`dom.rs`, `paint/page_boxes.rs`) | every fragment rectangle of the element (an inline element split across lines yields several). Empty when there is no box. |
| `parse_selector` | forced page-break rules (`pagination/page_breaks.rs`) | parses **one** selector (the caller splits the CSS list on `,`), in the document's URL context; `None` on invalid input. The handle is opaque to the upper layers. |

```rust
pub trait DomNode<'a>: Copy {
    fn key(self) -> NodeKey;
    fn parent(self) -> Option<Self>;
    fn children(self) -> impl Iterator<Item = Self> + 'a;
    fn layout_children_len(self) -> usize;
    fn layout_child(self, index: usize) -> Option<Self>;
    fn is_element(self) -> bool;
    fn is_text_node(self) -> bool;
    fn is_anonymous(self) -> bool;
    fn is_tag(self, tag: Tag) -> bool;
    fn tag_name(self) -> Option<&'a str>;
    fn inline_root(self) -> Option<Self>;
    fn attr(self, name: AttrName) -> Option<&'a str>;
    fn text(self) -> Option<&'a str>;
    fn inline_text(self) -> Option<&'a str>;
    fn box_vertical_bounds(self) -> Option<(f32, f32)>;
    fn matches_selector(self, selector: &SelectorHandle) -> bool;
    fn outer_html(self) -> String;
}
```

| method | contract |
| --- | --- |
| `key` | the same key `DomRead::node` accepts. |
| `parent` | DOM parent; `None` only for the root. |
| `children` | **DOM order**, text nodes included, lazily. The signature is `impl Iterator` on purpose: no `Vec`, no `Box`, no allocation. It must not include anonymous layout boxes (those are visible through `layout_child`). |
| `layout_children_len` / `layout_child` | the **layout tree** order, anonymous boxes included, used only by the forced-break walk (`page_breaks.rs`) so break rules attach to the box that actually owns the style. For nodes without a layout subtree return 0 / `None`. |
| `is_element` / `is_text_node` | disjoint; an anonymous box is neither a DOM element nor a text node unless the engine models it that way (Blitz: `is_anonymous` on element handles). |
| `is_anonymous` | true for layout-generated boxes that have no markup node (Blitz pseudo/anonymous boxes). XPointer paths skip them. |
| `is_tag` | must agree with `tag_name` for the `Tag` variants used: `A, Body, Canvas, Embed, Img, Object, Span, Style, Svg, Video`. Keep it as cheap as the engine allows (Blitz compares atoms). |
| `tag_name` | element's tag name; `None` for text/anonymous. Used to build XPointer path segments. ASCII-lowercase expected (`p`, `span`, ...). |
| `inline_root` | nearest ancestor (including self) whose element owns an inline layout, i.e. whose `inline_text()` is `Some`. For a text node this is its block. Used by XPointer resolution and by the text map to find the block of a text position. Hidden (`display:none`) text has no such ancestor on its layout path — but see 3.6: its DOM node must still be reachable. |
| `attr` | only the names in `AttrName` (`class`, `data-display`, `data-spine-*`, `href`, `id`, `name`, `src`, `style`) are ever asked for; compare attribute names as strings (the enum's `as_str`). Return the raw value. |
| `text` | text-node content; `None` for elements. This is the string XPointers address (codepoint offsets inside it). |
| `inline_text` | the block's **laid-out** inline text: the exact string that all `InlineLine.text` ranges, `TextPiece.range`s and `TextQuery` byte offsets index into. It is what the engine actually laid out (whitespace collapsed, transformations applied); it need not equal the DOM `text()` content. `None` when the node has no inline layout. |
| `box_vertical_bounds` | top and bottom of the element's own box (padding + border included) in chunk CSS pixels, `None` if the box is empty. Used to find the last element that started before a forced break. |
| `matches_selector` | only handles produced by the same document's `parse_selector`; downcast via `SelectorHandle::downcast_ref::<YourSelector>()` and return `false` for a foreign handle rather than panicking (the port stores a `Box<dyn Any>`). |
| `outer_html` | serialized HTML for the node (`outerHTML`). Used by debug/query APIs; must be valid HTML and include the node's own tag. |

`DomRect` is `{ x, y, width, height }` in CSS pixels as `f64`, matching the
engine's coordinate space; do not round.

`SelectorHandle::new(value)` boxes the adapter's parsed selector;
`downcast_ref::<T>()` retrieves it. One small allocation per parsed
selector; break rules are parsed once per chunk, so this is off the hot
path. Do not use a different `T` for parse and match.

### 2.3 Inline-layout port (`inline.rs`)

```rust
pub struct InlineLine {
    pub block: NodeKey,
    pub text: std::ops::Range<usize>,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub visual_top: f32,
    pub bottom: f32,
    pub ink_top: f32,
    pub select_top: f32,
    pub select_bottom: f32,
    pub own_top: f32,
    pub own_bottom: f32,
    pub source_element: Option<NodeKey>,
    pub placeholder: bool,
}

pub struct TextPiece {
    pub range: std::ops::Range<usize>,
    pub chars: Vec<Option<(NodeKey, u32)>>,
}

pub trait InlineRead: DomRead {
    fn for_each_inline_line(&self, visit: &mut impl FnMut(InlineLine));
    fn text_pieces(&self, block: NodeKey) -> Option<Vec<TextPiece>>;
    fn source_element_at(&self, block: NodeKey, byte: usize) -> Option<NodeKey>;
}
```

`InlineLine` fields:

- `block`: the element whose inline layout this line belongs to.
- `text`: byte range of the line inside `block.inline_text()`. Ranges of
  consecutive lines tile the block text in order (they may leave no
  gaps; `unwrap`-style consumers assume `text_start <= text_end` and
  `text_end <= inline_text().len()`).
- `left`/`right`: the line's horizontal extent in **chunk CSS pixels**
  (absolute, not block-local; include justification, exclude hanging
  whitespace as far as the engine exposes it).
- `top`/`bottom`: the metric line box in chunk CSS pixels.
- `visual_top`: `top`, extended to the element's own box top for a
  decorated first line (used for highlight boxes).
- `ink_top`: top of the line's actual glyph ink; the page paint window
  starts here so a descender is not clipped across pages. If the engine
  cannot measure ink, `= top`.
- `select_top`/`select_bottom`: the selection-box reference: font-level
  ink top and that top grown to the metric line height. Should depend on
  the font, not on the glyphs of this line, so consecutive boxes meet.
- `own_top`/`own_bottom`: the block's own box, used to shrink a formula
  token's selection box.
- `source_element`: element whose style span owns the line's **first**
  cluster.
- `placeholder`: `true` when the line is only the object-replacement
  character of a replaced element (image/SVG/video/canvas/object/embed)
  and carries no text. `collect_lines` skips these; a replaced element
  must therefore still expose its `<img>` node for image painting.

`for_each_inline_line`:

- Visits every laid-out line of the document, in layout order, lazily.
  Do not materialize a `Vec`; the caller builds its own storage.
- Only blocks with an inline layout produce lines. A block whose layout
  is hidden or has not been laid out produces none (this is how hidden
  text is excluded from rendered navigation).
- Geometry is chunk coordinates, i.e. the same space as `DomRead::
  client_rect`, independent of any scroll the engine applies to queries.

`text_pieces`:

- Returns the styled runs of one block's layout text, in layout order.
  The ranges must **partition** `inline_text()` exactly: the segmenter
  walks every piece, indexes into the block text with `range`, and zips
  characters with `chars`.
- `chars.len()` must equal the number of characters in
  `inline_text()[range.clone()]`.
- Each character maps to `(text node key, codepoint offset)` in that
  node, or `None` for generated content (counters, `::before`) or text a
  transform made impossible to invert. `None` characters are skipped,
  never guessed: XPointers must not point at text that did not come from
  the DOM.
- Returning `None` means "no inline layout for this block".

`source_element_at`: the element key whose style span owns the layout
character at block byte `byte`. Used to build a selection highlight with
the right inline style; return the deepest style-owning element.

### 2.4 Text-interaction port (`text_query.rs`)

All coordinates are the block's **local** CSS pixels, relative to
`content_origin`; y grows downward.

| method | contract |
| --- | --- |
| `word_range(block, byte)` | the word containing layout byte `byte`, as a byte range in `inline_text()`. Word boundaries are engine semantics (Blitz: parley's `word_from_point` heuristics; K2's U+FFFC trim happens above the port). The range should lie inside the block text; `word_at` compensates but does not fix wrong ranges. |
| `word_from_point(block, x, y)` | the word under a point. Points past the end of a line's glyphs must still return the last word of that line (production semantics: tapping trailing whitespace selects the word before it), not `None`. |
| `segment_x_bounds(block, line_range, line_left, slice, viewport_scale)` | x extent of `slice` (a byte range relative to the block text) within the line `line_range`, returned in the coordinate space of `line_left` (chunk CSS pixels, **multiplied by `viewport_scale`**). A whole-line slice must be measured from the painted glyph runs (justification included, hanging whitespace excluded - W7); any other slice may fall back to the selection geometry. `None` only when the slice is empty or outside the line. |
| `content_origin(block)` | origin of the block's **content** box (padding and border inset) in chunk CSS pixels. The caller subtracts it from absolute hit coordinates before calling the other methods. |
| `text_offset_at_point(block, x, y)` | byte offset in the block's layout text for a local point; clamp to the nearest character (never panic, never return an offset past the text). Must be consistent with `word_from_point` (the highlight-midpoint contract checks the composition). |

The engine-independent contracts (`cre-lib/src/testing/contracts.rs`)
encode the minimum semantics: XPointer/position round trips, monotone
line table, word-highlight midpoint round trip, hidden-text filtering and
a create/settle/relayout/drop lifecycle. Passing them is the acceptance
bar for a new engine; they are not a substitute for eyeballing a real
book.

### 2.5 Layout engine (`engine_port.rs`)

```rust
pub struct LayoutRequest<'a> {
    pub html: &'a str,
    pub base_url: &'a str,
    pub width: u32,
    pub height: u32,
    pub page_margin: f32,
    pub font_size: f32,
    pub viewport_scale: f32,
    pub embedded_styles_enabled: bool,
    pub stylesheet: Option<&'a str>,
    pub margins: MarginRequest,
    pub fonts: &'a [crate::image::FontBytes],
    pub net: Arc<dyn NetProvider>,
}
```

`MarginRequest { left, top, right, bottom, explicit }`: reader margins in
device pixels; when `explicit` is false the format generator's baked
padding applies instead. `width`/`height` are the reader's **page** in
device pixels (not the chunk: `vh`/`vmin` must resolve against the page),
`page_margin` is device pixels, `viewport_scale` is the device pixel
ratio. `fonts` are the reader's shared font blobs (also used by the
adapter for MathML discovery); `net` is the neutral resource provider.

```rust
pub struct PaintRequest<'a> {
    pub scale: f64,
    pub width: u32,
    pub height: u32,
    pub offset_x: u32,
    pub offset_y: u32,
    pub image_nodes: &'a [NodeKey],
    pub image_page_bottom: f32,
    pub image_scale: f32,
    pub image_offset_x: f32,
    pub image_offset_y: f32,
    pub images: &'a ImageRaster,
    pub resources: &'a cre_book::ResourceSource,
    pub base_url: &'a str,
    pub placed: &'a mut Vec<cre_paint::PlacedImage>,
}
```

`scale`/offsets are device-pixel geometry for the scene recorder;
`image_*` describe how to place pictures of this page slice. The
`ImageRaster` methods `placeheld_size` (image replaced by a size
placeholder) and `page_fit_image` (generated page-fit wrapper) tell you
which pictures must be painted from `resources`; push one
`cre_paint::PlacedImage` per visible fragment rect (`DomRead::
client_rects`) with the intrinsic size and `ImageFit::{Fill,Contain}`.
The remaining `placed` entries are drawn by `cre-paint` on top of the
scene.

```rust
pub trait LayoutEngine {
    type Doc;
    type Fonts: Clone + Send + Sync + 'static;

    fn create_fonts(
        fonts: &[crate::image::FontBytes],
        preferred_family: Option<&str>,
    ) -> Self::Fonts;

    fn create(request: &LayoutRequest<'_>, fonts: &Self::Fonts) -> Self::Doc;
    fn settle(doc: &mut Self::Doc);
    fn scroll(doc: &mut Self::Doc, y: f64);
    fn paint(doc: &mut Self::Doc, request: &mut PaintRequest<'_>, scene: &mut Scene);
}
```

| item | contract |
| --- | --- |
| `Doc` | the laid-out document. It may be `!Send`: the active chunk lives on the owning thread, and the parallel open-time pass lets the worker drop the DOM. Do not put thread-affine state behind shared references. |
| `Fonts` | built once per document (and rebuilt on a font change), cloned per layout worker, dropped with the document. Must be `Send + Sync`, cheap to clone (an `Arc` is the expected shape), and must be the only font handle the upper layers see. `create` must not rebuild it per chunk. |
| `create_fonts` | registers the reader's font blobs and resolves `preferred_family` case/space-insensitively against the registered families; also wires the generic families (`serif`/`sans-serif`/`monospace`) so generator CSS resolves to the reader face. The Blitz implementation in `cre-engine-blitz/src/blitz.rs` (`build_font_ctx_with_fallbacks`) is the sample. |
| `create` | the **only** place reader settings are applied. Copy fields from the request (font size, page size/scale, margins, stylesheet, embedded-styles flag); do not read configuration from anywhere else. Run the whole preparation pipeline: strip author styles when `embedded_styles_enabled` is false, apply the engine-gap rewrites, substitute the stylesheet tokens, insert base CSS, parse, lay out. |
| `settle` | runs the stabilization loop (resolve/handle-messages until quiescent) so the first paint is exact. Must be safe to call after `create` (the document callers never call it again; the contract tests and the lifecycle do), and deterministic. |
| `scroll` | sets the page origin so subsequent geometry reads and the scene are page-local. Callers set it explicitly before `paint` and before the image hit-test that reads `client_rects`; do not assume a previous page's scroll. |
| `paint` | records one page's draw commands into `scene` and fills `request.placed`. Do not change the document's layout; the only mutation should be internal paint state. |

### 2.6 Resource provider (`engine_port.rs`) and the adapter bridge

```rust
pub trait NetProvider: Send + Sync + 'static {
    fn fetch(&self, url: &url::Url) -> Result<Arc<[u8]>, String>;
    fn is_noop(&self) -> bool { false }
}
```

The containers (`cre-lib/src/net.rs`: `EpubNet`, `MapNet`, `FileNet`,
`EmptyNet`) implement this; a new engine does **not** implement it. What a
new engine needs is a bridge from this trait to its own callback/IO model,
inside the adapter crate (reference: `BlitzNet` in
`cre-engine-blitz/src/blitz.rs`).

Bridge contract:

- Call `fetch` with the **resolved absolute URL** and pass the returned
  bytes on unchanged; the upper layer already applied every stylesheet
  rewrite, font-face stripping, SVG rasterisation and page-fit
  substitution it needs. Do not rewrite resource bytes in the bridge.
- Keep the bytes shared: the provider returns `Arc<[u8]>` precisely so a
  font fetched by every chunk is not copied. Blitz's `Bytes::from_owner`
  converts without a copy; use the equivalent for the new engine.
- `is_noop` must stay aligned with the engine's handling of pending
  resources. `EmptyNet` deliberately returns `false` so the engine's
  pending-resource bookkeeping behaves exactly as before the split.
- Providers answer synchronously. If the new engine's callback model is
  asynchronous, complete the callback inline in the bridge (the providers
  never schedule work); do not block a thread waiting on the bridge.

---

## 3. Implicit contracts

These are not visible in the signatures but break the upper layers if
violated. They were all learned from concrete regressions.

### 3.1 Static dispatch and allocations

- The traits are not dyn-compatible on purpose (`children` returns
  `impl Iterator`, `DomRead` has a GAT). Never box them, never add `dyn`
  to shared code; CI fails on `dyn LayoutEngine|DomRead|DomNode|InlineRead|
  TextQuery`.
- Node handles are `Copy` and hold borrows; `children()` must not
  allocate. Line collection walks every node of every chunk; an
  allocation per node is visible in the open-time benchmark.
- `for_each_inline_line` is a callback so the caller owns the only `Vec`.

### 3.2 Byte ranges and the layout text

- `inline_text()` is the coordinate system for `InlineLine.text`,
  `TextPiece.range`, `TextQuery` byte offsets and XPointer block offsets.
  It is the **laid-out** text, not the DOM text.
- `TextPiece` ranges must tile the block text in order; characters inside
  a range must have exactly one entry in `chars`; generated characters
  are `None` and never converted into XPointer positions.
- A text node hidden by `display:none` must still exist in the DOM walk
  (`DomNode::text`) but must not appear as a `TextPiece` source (visible
  navigation filters by the source-node set of the layout map). The
  contract `contract_hidden_text` checks the fixture.

### 3.3 Coordinates

- Chunk coordinates everywhere in `InlineLine` geometry and
  `DomRead::client_rect(s)`: CSS pixels, absolute within the chunk, y
  down. Device pixels appear only where a request says so
  (`PaintRequest::scale`/offsets, `segment_x_bounds`'s
  `viewport_scale` multiplier).
- `TextQuery` points are block-local, relative to `content_origin`
  (content box, not border box). Callers subtract the origin themselves.
- `scroll` changes the engine's query coordinate space (Blitz subtracts
  the scroll from `client_rect(s)`). Upper layers always set the page
  origin with `scroll` before reading rectangles for that page. An engine
  that stores no scroll state can implement `scroll` as a no-op only if
  its `client_rect(s)` are already page-local - they are not for Blitz,
  so the port keeps the call.

### 3.4 Layout order vs document order

- `children()` is DOM order. `layout_child`/`layout_children_len` is
  layout order (anonymous boxes included) and is used only to decide
  which box a `page-break-*` selector applies to.
- `for_each_inline_line` emits layout order; `collect_lines` re-sorts
  formula tokens by `sort_top`, so ties there must be irrelevant.

### 3.5 Word and highlight semantics

- `word_from_point` past the glyph end returns the last word of the line;
  the highlight is measured from glyph runs for whole lines (justified
  lines are wider than their paint) and from selection geometry for
  partial slices (W7).
- The acceptance test is the midpoint round trip: take a point, get a
  word, measure its highlight, resolve the highlight's midpoint, get the
  same word. Raw point-in-rectangle containment is **not** the contract.

### 3.6 Hidden and replaced content

- Hidden text: DOM node exists, no inline layout, no lines, no
  `text_pieces` source.
- Replaced elements (img/svg/video/canvas/object/embed): the layout may
  expose an object-replacement line; mark it `placeholder: true` so line
  collection skips it. The element itself stays reachable by key for
  `client_rects` and image placement.

### 3.7 Engine-gap workarounds

Anything that exists only because the engine gets HTML/CSS wrong belongs
to the adapter crate, not to shared code (D3). The shared, neutral
compatibility rewrites (multi-column removal, `<font size>` handling,
absolute font-size keywords, table cell widening, author-style stripping)
live in `cre_book::preprocess` because both the adapter and the
stylesheet provider need them; a new engine should reuse them where its
gaps match and add its own in its crate.

### 3.8 Inlining is part of the size budget

Port implementations must carry `#[inline]` (the Blitz adapter does).
Without it, ThinLTO stops merging identical code across the new crate
boundary: the armv7 `.so` grew 88 KiB - over the G6 allowance - until
the hints went in. Add them to the new adapter's port impls from the
start.

### 3.9 Feature selection

Features are additive. The guard in `cre-lib/src/engine/mod.rs` must
reject zero engines and two engines; a new engine that is merely another
`#[cfg(feature)]` alias without the guard can silently compile against
two `ActiveEngine` definitions.

---

## 4. Repository changes

### 4.1 New files (the adapter crate)

Create `crates/cre-engine-<name>/`:

```
Cargo.toml
src/lib.rs          # re-exports the API, defines the Doc wrapper,
                    #   the NetProvider bridge; declares modules
src/<engine>.rs     # LayoutEngine impl: create/settle/scroll/paint,
                    #   create_fonts, preprocessing
src/dom.rs          # DomRead/DomNode impls (+ element_is_tag)
src/inline.rs       # InlineRead impl
src/text_query.rs   # TextQuery impl
src/ids_ext.rs      # NodeKey <-> engine node id conversions
src/image.rs        # image placement into PaintRequest::placed
```

`Cargo.toml` depends on `cre-engine-api`, `cre-book`, `cre-paint` and the
engine's own crates; it must not depend on `cre-lib` (a back-edge would
be a cycle).

File roles, using the Blitz adapter as the reference:

| file | reference |
| --- | --- |
| `lib.rs` | `cre-engine-blitz/src/lib.rs` (re-exports, `BlitzDocument` wrapper with `Deref`, bridge) |
| engine impl | `src/blitz.rs` (pipeline, `Fonts`, network bridge `BlitzNet`) |
| DOM port | `src/dom.rs` (handles, selector downcast, `element_is_tag`) |
| inline port | `src/inline.rs` (line walk, text pieces) |
| text port | `src/text_query.rs` |
| id conversion | `src/ids_ext.rs` (including the size/order assertions) |
| image placement | `src/image.rs` (`collect_placed_images`) |
| engine-specific MathML/ink | `src/mathml/`, `src/math_measure.rs`, `src/ink.rs` - only if the engine lacks the capability |

A local document wrapper is mandatory unless the document type is local,
because of Rust's orphan rule: `impl ForeignTrait for ForeignType` is
rejected outside the defining crate. Blitz's `BlitzDocument(HtmlDocument)`
with `Deref`/`DerefMut` keeps every method body operating on the inner
document unchanged.

### 4.2 Files to edit

1. **`Cargo.toml`** (workspace): add
   `"crates/cre-engine-<name>"` to `members`.
2. **`crates/cre-lib/Cargo.toml`**:
   ```toml
   [features]
   engine-<name> = ["dep:cre-engine-<name>"]

   [dependencies]
   cre-engine-<name> = { path = "../cre-engine-<name>", optional = true }
   ```
   Keep `default = ["engine-blitz"]` unless the new engine should become
   the default.
3. **`crates/cre-lib/src/engine/mod.rs`**: add the selection block and
   extend the guard. Current shape:
   ```rust
   #[cfg(feature = "engine-blitz")]
   pub(crate) use cre_engine_blitz::BlitzEngine as ActiveEngine;
   // ... EngineDoc / EngineFonts aliases under the same cfg

   #[cfg(not(feature = "engine-blitz"))]
   compile_error!("exactly one engine feature must be enabled: engine-blitz");
   ```
   New shape:
   ```rust
   #[cfg(feature = "engine-<name>")]
   pub(crate) use cre_engine_<name>::YourEngine as ActiveEngine;
   #[cfg(feature = "engine-<name>")]
   pub(crate) type EngineDoc = <ActiveEngine as LayoutEngine>::Doc;
   #[cfg(feature = "engine-<name>")]
   pub(crate) type EngineFonts = <ActiveEngine as LayoutEngine>::Fonts;

   #[cfg(all(feature = "engine-blitz", feature = "engine-<name>"))]
   compile_error!("exactly one engine feature must be enabled, not several");
   #[cfg(not(any(feature = "engine-blitz", feature = "engine-<name>")))]
   compile_error!("exactly one engine feature must be enabled");
   ```
   (Keep one alias block per engine; do not place two `ActiveEngine`
   definitions under overlapping features.)
4. **`crates/cre-lib/src/testing/contracts.rs`**: add
   ```rust
   #[test]
   fn <name>_engine_passes_the_contracts() {
       let (blobs, _) = fonts();
       let engine_fonts = <YourEngine as LayoutEngine>::create_fonts(&blobs, None);
       let request = request(CONTRACT_HTML, &blobs);
       let mut doc = <YourEngine as LayoutEngine>::create(&request, &engine_fonts);
       <YourEngine as LayoutEngine>::settle(&mut doc);
       contract_xpointer_round_trip(&doc);
       contract_line_table(&doc);
       contract_word_highlight(&doc);
       contract_hidden_text(&doc);
       contract_lifecycle::<YourEngine>();
   }
   ```
   The five contract functions already exist; do not fork them.
5. **`.github/workflows/ci.yml`**:
   - Keep the rule "only `cre-engine-blitz` may depend on `blitz-*`/
     `parley`".
   - Add the new engine's own library crates to the reverse-dependency
     loop if they must never be reachable from other workspace crates,
     and rely on the existing depth-1 checks that `cre-lib` and
     `cre-engine-api` have no engine dependency.
   - The `dyn`-trait grep list does not change (the traits are the API
     ones); add the new crate to the search path if it lives outside
     `crates/` (it will not).
6. **`scripts/engine_seam_metrics.sh`**: optional. The tracked symbols
   are Blitz/parley names in `cre-lib/src`; a new engine crate does not
   change them. If you want the ratchet to cover the new engine's types,
   add their names to `symbols`. Keep the D1 allowlist empty.
7. **`docs/ARCHITECTURE.md`**: add the crate to the crate table and note
   the selection feature (the "How to add an engine" section points here).
8. **`docs/ENGINE_PORT_NOTES.md`**: record adapter decisions (wrapper
   type, selector representation, font handle, image placement) and any
   contract that had to be reinterpreted.
9. **`Cargo.lock`**: regenerated automatically; commit it.

Do **not** modify:

- `layout.rs`, `document/**`, `pagination/**`, `reading/**`,
  `paint/**`, `lib.rs`'s upper-layer logic - they consume only the
  neutral API through `crate::engine`;
- `cre-engine-api` - unless the contracts expose a port leak;
- `cre-book`, `cre-paint` - unless the engine needs a new neutral helper
  (then place it there, not in `cre-lib`).

---

## 5. Verification

Run in this order; all gates are defined in `ENGINE_PORT_PROGRESS.md`.

1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` - includes the new engine's contract test;
   332 tests currently pass, the number may only grow.
4. Golden master (Blitz baseline): `scripts/engine_golden.sh`. The golden
   is byte-for-byte for Blitz; once the new engine is the default, keep
   the Blitz golden as a regression baseline and create an equivalent
   for the new engine before trusting G3 for it.
5. `cargo check -p cre-lib --target armv7-unknown-linux-gnueabi` (and the
   gnueabihf check CI uses).
6. `deslop-please --allow .deslop-please.allow` at zero new diagnostics.
7. G5: `scripts/engine_baseline.sh open` and `micro` against an
   interleaved worktree at the pre-change commit; open+layout and
   render within +1 %, hit_test/word_at p50 within +2 %, accounted
   memory fields exactly equal.
8. G6: device build (`scripts/build-cre-lua-luajit-module-koxtoolchain.sh
   kindlepw2`), `.so` at most +16 KiB and the exported symbol set
   unchanged (`nm -D --defined-only`, compare the SHA-256).
9. G7: `scripts/engine_seam_metrics.sh`; D1 violations 0 and no tracked
   symbol increase in `cre-lib/src`.
10. `cargo tree` boundary: only the adapter crate depends on the engine
    libraries; `cre-lib` and `cre-engine-api` stay engine-free.

If a contract cannot be satisfied without changing a trait: stop, write
it to `ENGINE_PORT_NOTES.md`, change the trait in its own commit, re-run
the Blitz adapter and the golden master, and only then continue the new
adapter.

---

## 6. Reference implementations

- **Minimal**: `cre-lib/src/testing/text_only.rs` - fixed-width lines, a
  tiny html/body/p/span DOM, no CSS, no painting. About 500 lines and
  implements every port; use it as the skeleton when starting a new
  adapter, then replace each piece with the engine's real behaviour.
- **Full**: `cre-engine-blitz/src/` - the production adapter. Read
  `blitz.rs` first (create pipeline and `Fonts`), then `dom.rs`,
  `inline.rs`, `text_query.rs`, `image.rs`, `ids_ext.rs`, and `lib.rs`
  (wrapper and network bridge).

The plain-text engine is also the proof that the ports contain no Blitz
assumption: it passes all five contracts unchanged.

---

## 7. Checklist

Ports implemented:

- [ ] `DomRead`: `type Node`, `root`, `node`, `client_rect`,
      `client_rects`, `parse_selector`
- [ ] `DomNode` (Copy handle): all 17 methods of section 2.2
- [ ] `InlineRead`: `for_each_inline_line`, `text_pieces`,
      `source_element_at`
- [ ] `TextQuery`: `word_range`, `word_from_point`,
      `segment_x_bounds`, `content_origin`, `text_offset_at_point`
- [ ] `LayoutEngine`: `Doc`, `Fonts`, `create_fonts`, `create`,
      `settle`, `scroll`, `paint`
- [ ] `NetProvider` bridge for the engine's callback model
- [ ] Image placement into `PaintRequest::placed` (placeholder and
      page-fit pictures)
- [ ] `#[inline]` on all port implementations

Contracts understood: `NodeKey` stability/order, layout-text byte ranges,
DOM vs layout order, coordinates, hidden text, placeholder lines, word
semantics, scroll coupling, font handle thread-safety, `is_noop`
semantics, engine-gap workarounds live in the adapter.

Repository edits:

- [ ] workspace member
- [ ] `cre-lib` feature + optional dependency
- [ ] `ActiveEngine`/`EngineDoc`/`EngineFonts` block and the extended
      `compile_error!` guard
- [ ] contract test in `testing/contracts.rs`
- [ ] CI boundary rules
- [ ] docs (`ARCHITECTURE.md`, `ENGINE_PORT_NOTES.md`)
- [ ] `Cargo.lock`

Gates: fmt, clippy, tests, golden (Blitz), armv7 check, deslop, G5, G6,
G7, `cargo tree`.

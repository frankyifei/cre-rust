# Repository review, 2026-11

A whole-workspace review (about 43 400 lines across 14 crates) covering
correctness, memory safety, performance, TODO progress and engineering
practice. High-severity findings were checked against the source; line
numbers refer to the tree at review time.

Overall the workspace is in unusually good shape: `cargo clippy --workspace
--all-targets` is clean, `cargo fmt --check` passes, 304 `#[test]`s plus
proptests run with no `#[ignore]`, and the 2 700 lines of docs track the code.

Each finding carries a status line: `open`, or `fixed in <subject>` with a
regression test where one is feasible.

---

## 1. Correctness and memory safety

**R1 — Panics can unwind across LuaJIT.** `crates/cre-lua/src/lib.rs` has 159
`unsafe extern "C-unwind" fn` entry points but only about ten bodies catch
panics. LuaJIT is C with `setjmp`/`longjmp`; a Rust panic unwinding through it
is undefined behaviour and leaves the Lua stack half updated. Example
unguarded paths: `doc_set_header_progress` (lib.rs:3231) and
`module_render_image_data` (lib.rs:1385).
*Fix:* route every entry through one `catch_unwind` shim that converts the
panic to `luaL_error`/`0`, and keep all Lua calls inside that guard.
Status: open.

**R2 — No userdata type validation.** `luaL_checkudata`/`luaL_testudata`/
`lua_getmetatable` appear zero times in `cre-lua`. `lua_touserdata` returns a
lightuserdata pointer verbatim (lib.rs:903, 913, 928, 935, 1035), so
`getmetatable(doc).getPages(any_buffer)` makes `sync_layout` read a
`Document` out of an arbitrary buffer. `cre.cpp` guards every method with
`luaL_checkudata`.
*Fix:* check the metatable (or a type tag) in `doc_ref`/`doc_mut`/
`push_image`-related entries and return `0`/`nil` on mismatch.
Status: open.

**R3 — `doc_load` holds `&mut Doc` across callbacks that re-enter it.**
`lib.rs:1666` takes `doc_mut`, then `lua_pcall` (1672, 1680–1685) runs the
reader's load callback. Any document method the callback calls takes a second
borrow (`doc_ref`/`doc_mut`, lib.rs:901–948), and `sync_layout` writes through
it. Mutable aliasing is UB and the load callback does read document state.
*Fix:* take the registry ref, end the borrow, run the callback, re-acquire.
Status: open.

**R4 — Wrong stack index in `doc_get_stylesheets_matching_rulesets`.**
`lib.rs:3677–3682` pushes an extra `"1"` before the stylesheet and then calls
`lua_rawseti(l, -2, 1)`; stack slot -2 is the string, so Lua raises
`table expected` and longjmps over Rust frames.
*Fix:* drop the extra push (cre.cpp pushes only the CSS, then
`rawseti(-2, i+1)`).
Status: fixed in `Fix the stack index in getStylesheetsMatchingRulesets`.

**R5 — Image scale cache keyed by a recyclable pointer.** `cre-paint/src/
lib.rs:47–67` keys the cache on `data.as_ptr()` plus length. `draw_placed_
images` decodes a fresh `Vec` per image and drops it at the end of the loop;
same-sized images usually get the same allocation back, so image 2+ can be
painted with image 1's pixels. The cache also clears wholesale at eight
entries.
*Fix:* keep the source blob/`Arc` alive in the cache value and compare with
`Arc::ptr_eq`, or key on a stable image id; evict as a real LRU.
Status: open.

**R6 — Full-text search indexed past an empty page list.** `search.rs:131`
did `self.page_table.pages()[page - 1]` while `page_count()` (lib.rs:1115)
is `len().max(1)`. A zero-chunk document (supported: `begin_lazy_open` and
`ensure_layout` both branch on `count == 0`) passes the `all_fresh` check
vacuously and would index out of bounds. No public open path built such a
document at review time — a spine with no readable documents is rejected —
but the access was unchecked.
*Fix:* iterate the page list with `enumerate` and derive the page number
from the index, so an empty list produces no hits by construction.
Status: fixed in `Iterate the page list in search instead of indexing it`.

**R7 — Malformed books can force OOM or stack overflow.** Input is
untrusted:
- `cre-epub/src/lib.rs:374` sizes a read with `Vec::with_capacity(entry.size())`
  before inflating; a zip bomb aborts before decompression starts. Use a
  `Read::take(MAX)` cap.
- `cre-book/src/images.rs:44` and `cre-epub/src/lib.rs:320` multiply two
  header `u32`s (`width * height * 4`), overflowing on debug/32-bit and
  defeating memory budgets. Use `saturating_mul` and reject implausible
  sizes.
- `cre-pdb/src/lib.rs:942/535/616` allocate directly from header counts (up
  to ~1e12). Clamp by remaining input.
- DOM/XML walks recurse on nesting depth without limits: `cre-mathml`
  (582/2014/2162), `cre-fb2:279`, EPUB NCX/NAV parsers, `cre-lib`
  `collect_lines_inner` (1600), `collect_content_boxes_into` (3834),
  `collect_math_boxes_into` (3784), `xpointer.rs:584`.
*Fix:* byte caps, saturated arithmetic, and a depth limit (or an explicit
work stack) in every recursive walk.
Status: open.

**R8 — Fixed-layout page size is unbounded.** `parse_fixed_layout`
(lib.rs:3120–3132) accepts any positive `f32`; `document.rs:925–934` casts it
straight into the Blitz viewport. `data-cre-fixed-layout="1000000x1000000"`
makes layout run at a gigantic ICB on a 256 MB device.
*Fix:* reject non-finite values and clamp to a small multiple of the reader
viewport.
Status: open.

**R9 — Two chunk-layout pipelines are drifting.** `ensure_chunk`
(render.rs:386) re-parses a chunk itself, while `layout_chunk_html`
(layout.rs:378) applies `strip_font_faces`, `fit_cover_images`, SVG inlining
and the explicit bottom margin. The active chunk can therefore disagree with
the page table used for XPointer navigation, MOBI/KF8 plate pages lose their
fit, and disabling embedded fonts is undone on re-parse.
*Fix:* make `ensure_chunk` reuse `layout_chunk_html`.
Status: open.

## 2. Consistency and maintainability

**R10 — `rgba_to_gray` applies alpha twice.** `cre-paint/src/lib.rs:825–833`
receives premultiplied tiny-skia pixels; compositing over white is
`luma + 255 - a`, but the code computes `(luma*a + 255*(255-a))/255`. Every
anti-aliased edge is darkened (50% white becomes 191).
Status: fixed in `Composite premultiplied pixels once in rgba_to_gray`.

**R11 — Straight-alpha blend writes into a premultiplied pixmap.**
`blend_pixel_data` (lib.rs:1402–1439) divides by `out_a`, but when the
destination is transparent (layer rendering, text shadows) the pixmap expects
premultiplied channels; colours come out too bright.
*Fix:* `out = src*src_a + dst*(1-src_a)` with no divide.
Status: fixed in `Store premultiplied channels in the transparent blend path`.

**R12 — Full-page clip shortcut ignores the transform.**
`cre-paint/src/raster.rs:558/574–577` compares the element-local rect against
page size; inside a tile layer the size is the tile, so a real clip can be
dropped.
Status: open.

**R13 — Background layout errors are swallowed and reported as complete.**
`layout.rs:844–846` breaks on error; the disconnected channel is treated as
finished (`drain_background_layouts`, layout.rs:877–933), so the document
claims complete layout while chunks stay provisional.
Status: open.

**R14 — Page-keyed caches survive page renumbering.**
`drain_background_layouts` calls `rebuild_view()` but does not clear
`page_image_cache`/`page_boxes_cache` (render.rs:334–360, text.rs:887–908),
which are keyed by page number only. After an earlier chunk changes length,
a cached bitmap can describe a different page.
Status: open.

**R15 — `ttf_parser::Face::parse(...).expect(...)`.** `cre-paint/src/
lib.rs:1215`: a malformed embedded font that fontique accepted terminates the
process while painting. Cache an `Option<Face>` and skip the run.
Status: open.

**R16 — FB2 attributes are interpolated unescaped.** `cre-fb2/src/
lib.rs:342–355` inserts `id`/`href` raw into generated `<a>`/`<img>` markup;
other branches already use `escape_html`. A quote in an attribute breaks the
document.
Status: fixed in `Escape FB2 link and anchor attributes in generated HTML`.

**R17 — Link geometry can contain infinities.** `cre-lua/src/lib.rs:4355–
4384` folds `INFINITY` over an empty rect list and casts to `i64`, producing
`i64::MAX` coordinates; page margins are also missing versus cre.cpp.
Status: open.

**R18 — `rebuild_view` re-clones everything per background batch.**
lib.rs:939–997 re-clones every page-start XPointer (page_table.rs:273) and
remaps every TOC entry. On a 15 000-page book that is hundreds of KB copied
per install batch. Keep the per-chunk vec as sole owner and navigate by
`(chunk, local page)`.
Status: open.

**R19 — `Document::open_inner` is 570 lines with near-identical format
arms.** document.rs:112–681 repeats the same metadata → resources → chunks
sequence for FB2/MOBI/AZW3 and calls the 17-argument `build_from_sources`
four times.
*Fix:* one `open_map_backed_book(...)` helper with a struct of options.
Status: open.

**R20 — Dead and duplicated code.** `PageBitmap::new` and
`ColorPageBitmap::new` are unused; `image_draw_stats` duplicates
`image_draw_stats_and_rects`; `render_page_rgba` pushes four `Vec` values per
pixel.
Status: open.

**R21 — MOBI/KF8 copy-paste.** EXTH→metadata, section-TOC fallback and base
CSS are near-identical (`cre-mobi` 148–169/523–557/235–248 versus `cre-kf8`
253–275/1057–1089/349–361); `cre-pdb`/`cre-book` each have an attribute
parser and an `escape_*` helper.
Status: open.

**R22 — `push_int` clamps by magnitude, not sign.** `cre-lua/src/
lib.rs:1045–1048` maps every out-of-range value to `lua_Integer::MAX`; on the
32-bit ARM build a large negative value becomes a large positive one.
Status: fixed in `Clamp push_int toward the sign of the value`.

**R23 — `doc_get_lang_tag` uses the metadata-only accessor.** lib.rs:3583
takes `doc_lazy_ref` but then calls `current_page()`/`text_at()`/`word_at()`,
which may run before layout is synced. Use `doc_ref`.
Status: fixed in `Use the synced document accessor in getLangTag`.

**R24 — Unchecked arithmetic in header progress marks.** `cre-lua/src/
lib.rs:3231` computes `10_000 * (page - 1)` from a Lua-supplied integer; a
huge value overflows (panic in debug, wrong mark in release).
Status: fixed in `Compute header progress marks without overflow`.

## 3. Performance

**R25 — `LayoutTextMap` rebuilt per line/offset query.**
`xpointer.rs:125–182` walks every cluster of a block and clones every owned
text node (`RunTextCursor::new`); `text.rs:701–707` calls it three times
inside the per-line loop of `clipped_lines_between_xpointers`, so a highlight
costs O(lines × block chars) with text cloning. Build the map once per block
at activation and binary-search run ranges.
Status: fixed in `Cache per-block layout maps for the active chunk`.

**R26 — Whole-chunk string copies.** `create_document` (lib.rs:3185–3330)
returned `to_string()` even when a preprocessing stage was a no-op;
`insert_style` lowercased the whole chunk to find `</head>`; each EPUB spine
document is lowercased four to six times and decompressed at least three
times.
The preprocessing stages now return `Cow` (and `rewrite_ruby` in cre-book),
the lowercase passes are case-insensitive searches, and one owned copy is
made before the in-place stage. R37 removed the eager normalization passes
(and their lowercase checks and re-decodes); the per-decode lowercase calls
inside `spine_document_at` (viewport/body/styles scanning) remain open.
Status: partially fixed in `Keep chunk preprocessing borrowed until a stage
actually rewrites`.

**R27 — Full DOM walk per rendered page.** `collect_placed_images`
(lib.rs:2304–2396) runs twice per page render and allocates a `String` per
element (`name.local.to_string() == "img"`), then resolves every image in the
chunk. `find_image_keys_at` repeats the walk per long-press. Precompute the
chunk image table at activation and compare `as_ref()`.
Status: fixed in `Record a chunk's image elements once instead of walking
the DOM per page`.

**R28 — `first_non_blank_line_flow` is O(pages × lines).**
lib.rs:3630–3654 scans every line of the chunk per page and builds a `String`
per line. Precompute a `has_text` flag or keep a monotonic cursor.
Status: fixed in `Read each line's text once when numbering pages`.

**R29 — Search materialises every hit before truncating.** `search.rs:78–88`
collects all matches then applies direction/`max_hits`; a two-character query
in a large book allocates every `TextBox` and XPointer first. Apply direction
inside the page loop and stop at `max_hits`.
Status: fixed in `Filter search hits by direction while scanning pages`.

**R30 — Box shadows always allocate a full-page mask.**
`raster.rs:513–535` blurs the whole page (six passes) for any shadow size.
Compute the shadow bounds grown by 3σ and reuse the text-shadow filter
region.
Status: fixed in `Blur box shadows in their own region instead of the whole
page`.

**R31 — Gamma LUT rebuilt per glyph run.** `cre-paint/src/lib.rs:1212,
1021–1035` recomputes 256 `powf`s per run when contrast is not 1. Build it in
`Rasterizer::new`.
Status: fixed in `Build the glyph coverage LUT once per page`.

**R32 — `PaintCache` evicts FIFO, not LRU.** `cre-paint/src/lib.rs:369–399`
never refreshes order on `get`, so common glyphs are evicted before rare ones
and paging back re-rasterises.
Status: fixed in `Evict glyph masks by last use in PaintCache`.

**R33 — KF8 open is quadratic.** `cre-kf8/src/lib.rs:583` and `:910` scan the
whole part per link target; `Part::insert` (465–479) splices and re-sorts per
fragment. Build id/offset maps once and assemble parts from segment lists.
Status: fixed in `Make KF8 assembly and link indexing linear`.

**R34 — MathML rows are quadratic.** `cre-mathml/src/lib.rs:704–815` runs
subtree extents per child and per-operator sibling scans, allocating a
`String` per token. Memoise extents and pair fences in one pass.
Status: fixed in `Read MathML operator text once per row`.

**R35 — Page breaks re-parse selectors per element.**
`cre-lib/src/page_breaks.rs:238–251` calls `matches_selector` per element and
rule; blitz-dom re-parses the selector string every call. Parse once.
Status: fixed in `Parse page-break selectors once per chunk`.

**R36 — Font blobs are capped by count, not bytes.**
`cre-lib/src/net.rs:117–136` (duplicated at 195–211, 287–307) keeps at most
eight entries; eight 10–30 MB CJK fonts can pin >100 MB. Cap by total bytes.
Status: fixed in `Bound the shared font blob cache by bytes`.

**R37 — EPUB `pinned` map is unbounded.** `cre-epub/src/lib.rs:140` keeps
every rewritten spine document for the session, against the bounded-LRU
rationale at 105–108; `touch` is O(n) with a `String` clone. Rewritten
documents have zip entries and can live in the normal LRU.
Status: fixed in `Normalize spine documents at decode instead of pinning
rewritten copies`.

**R38 — Image size probes re-inflate and are not cached.**
`cre-epub/src/lib.rs:315`–`407–421` re-inflates up to 512 KiB per probe;
`piece_image_bytes` (1075) probes the same image repeatedly during chunk
planning. Cache `(mime, size)` per key.
Status: fixed in `Cache image size probes and read file headers instead of
whole pictures`.

## 4. TODO progress

`TODO.md` matches the code: names are complete, behaviour is often a stub.
The highest value-over-effort items:

- `setViewMode`/`setVisiblePageCount` still only store values (lib.rs:3182,
  3344); `page_table` is a pure module now, so real layout modes are within
  reach. Status: open.
- `getTextFromPositions` ignores `drawSegmented`/`includeImages`
  (lib.rs:2691–2692), which dictionary selection needs. Status: open.
- `buildAlternativeToc` only sets a flag (lib.rs:3482). Status: open.
- `getToc` invents page 1 when a target cannot be resolved. Status: open.
- `getFullHeight` returns an estimate rather than the full layout height.
  Status: open.
- Cache-file APIs (`hasCacheFile`, `isCacheFileStale`, `invalidateCacheFile`)
  return fixed values; at minimum report "no cache" consistently. Status:
  open.
- `drawCurrentPage` ignores arguments 4–7 (invert colours/images, smooth
  scaling, dithering); invert is used on Kindle. Status: open.
- Hyphenation is declared but not applied (`getHyphenationForWord` returns
  its input); keep the README honest. Status: open.

## 5. Engineering

**R39 — No CI.** There is no `.github` directory, yet clippy, fmt and tests
are all currently clean. Suggested jobs: `cargo fmt --check`,
`cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`, and an ARMv7 `cargo check` for the Kindle target.
Status: open.

**R40 — Very large files.** `cre-lib/src/lib.rs` 5 121 lines, `cre-lua/src/
lib.rs` about 5 070, `cre-epub/src/lib.rs` 4 147, `cre-mathml/src/lib.rs`
2 912. cre-epub has clear seams (resource/chunk/html/toc/parse, with 1 300
lines of tests at the end); cre-lua should be regrouped with the R1 shim.
Status: open.

**R41 — Toolchain declaration.** `rust-toolchain.toml` pins 1.99.1 while
`Cargo.toml` declares `rust-version = "1.91"`. Either add a 1.91 check job
that enforces the MSRV claim or move `rust-version` up to the toolchain.
Status: open.

**R42 — Upstream pins and workaround inventory.** Blitz/anyrender moved off
git revisions to the crates.io releases (`blitz-*` 0.3.0-beta.6, `anyrender`
0.15.1) on 2026-11-28; all upstream deps now resolve to one version each.
The workaround inventory now lives in `docs/blitz-beta6-workaround-review.md`:
it cross-checks our patches against the beta.4-to-beta.6 upstream history and
records which ones can be re-evaluated, which must stay, and which upstream
features to watch. Check it when bumping the pin.
Status: fixed in `Document the beta.4 to beta.6 workaround review`.

**R43 — Format crates lack hostile-input regression tests.** The 304 tests
live mostly in `cre-lib/tests`; truncated zips, oversized image headers and
deeply nested XML (R7) deserve one regression test each, which also matches
the project rule "add a regression test for each bug".
Status: open.

**R44 — FFI conventions are not written down.** The invariants in R1–R3
(metatable checks, panic policy, borrow rules) live only in the code. A
`docs/FFI-SAFETY.md` would keep them from being lost in refactors.
Status: open.

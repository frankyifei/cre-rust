# Blitz Workaround Review (beta.4 -> beta.6 -> beta.8)

> **Latest review (2026-12-18, beta.6 -> beta.8)** is section 0 below; the
> beta.6 comparison further down is kept as a historical record.

## 0. 2026-12-18 beta.6 -> beta.8 upgrade review

Baseline: HEAD `44077e3` after `483f929` -> this upgrade. Dependencies aligned
to blitz-dom / blitz-html / blitz-paint / blitz-traits `=0.3.0-beta.8`,
anyrender `0.16`, anyrender_svg `0.17`, anyrender_vello_cpu `0.20` /
vello_cpu `0.5`, parley `0.14`, stylo `0.26`, taffy `0.17`, usvg / resvg
`0.51`, skrifa `0.50` / read-fonts `0.47`.

Upstream range: blitz main `1c447cb07` (v0.3.0-beta.6 tag)..`f3e1f42`
(0.3.0-beta.8 release, #2024; beta.7 in between is `ac35274`), about 120
commits in total (including all main changes after the beta.6 tag up to
beta.8).

### 0.1 API / behavior changes requiring adaptation (landed)

- `PaintScene::draw_glyphs` / `GlyphRunCommand`: `hint: bool` -> `pixel_snap:
  GlyphPixelSnap` (anyrender 0.16 / Blitz #1888). cre-paint's vello-cpu replay
  now passes `cmd.pixel_snap`; the tiny-skia backend neither hinted nor snapped
  baseline before, so its semantics are unchanged.
- `BaseDocument::resolve(now)` -> `resolve_frame(now)`; for single-frame
  resolution without a clock, use `resolve_at_time_origin()` (#1831).
  cre-engine-blitz's settle loop and MathML measurement now use
  `resolve_at_time_origin()`, equivalent to the old `resolve(0.0)` and it
  avoids triggering the time-rollback assertion.
- `blitz_paint::paint_scene`'s `scale` parameter became `visual_zoom`; layout
  scale is read from `doc.viewport().scale_f64()` (#1970). `PaintRequest.scale`
  was renamed `visual_zoom`: normal pagination passes `1.0`, fixed-layout
  pagination passes `fit` (otherwise normal pages would be double-scaled by
  viewport_scale).
- usvg 0.51 removed `Options.fontdb` in favor of `Resolvers.font: &dyn
  FontResolver` (`FontdbResolver::new`). cre-engine-api::render_svg_scaled
  (resvg image-resource rasterization) was adapted; `svg_font_database`
  continues to provide reader fonts for the resvg image path.
- Dependency tree alignment: usvg/resvg 0.50->0.51, skrifa 0.49->0.50,
  read-fonts 0.46->0.47, parley 0.13->0.14, stylo 0.24->0.26, taffy
  0.16->0.17; Cargo.lock keeps a single version for the font parser and SVG
  stack.
- Upstream new behavior (no code changes needed, but affects baselines/usability):
  `@font-face unicode-range` wired into fontique (`7c467fe`), web-font load
  recomputes font-relative units (`0de018d`), extended SVG presentation
  attributes (`f76916a`, only maps hints on DOM elements and does not pass HTML
  document CSS into inline SVG), layout/border/text decoration snap to device
  pixels (`0ffca45`, `b08953f`), fractional-pixel raster image draw sizes
  preserved (`ecee2c7`), basic multicol implementation (`6952488`), legacy
  colors (`a1a6be3`), image load/error events and request tracking (`898476d`,
  `c75b1cd`, `4e55c11`).

### 0.2 Compatibility layers removed

- **tiny-skia backend capabilities completed (2026-12-18, W2/W5/W6)**:
  `PushMaskLayer`, `Paint::Pattern` (and pattern resvg pre-rasterization
  removed), `AntiAliasing`, glyph stroke/embolden/pixel_snap, stroke transform
  scaling, and filter DAG/edge mode/anisotropic blur are all implemented;
  regressions are covered by cre-paint unit tests and cre-lib render tests.
- **Resvg pre-rasterization of inline SVG `<pattern>` (old W2) removed
  (2026-12-18)**: after the tiny-skia backend implemented `Paint::Pattern`,
  `prepare_inline_svgs` only injects document CSS into inline SVG; patterns are
  produced natively by `anyrender_svg` and rasterized by our backend. Covered
  by the `svg-pattern.epub` regression and
  `inline_svg_uses_document_css_and_pattern_fills`.
- **Resvg pre-rasterization of inline SVG `<text>` (old K3 text half / K10)
  removed**: upstream `49ca7ba` (#1889, Resolve SVG fonts through the
  document's Fontique FontContext) makes inline SVG parsing (`parse_svg` /
  `ImageHandler`) select fonts through the document's Fontique context and
  converts `<text>` to vector paths while parsing. Our `FontContext` already
  registers reader fonts and configures generic serif/sans-serif fallback, so
  `prepare_inline_svgs` no longer needs to replace SVGs containing `<text>`
  with PNGs; images with `<a>` hotspots no longer have the "keep the link or
  keep the text" exception (`contains_svg_anchor` removed).
  - Retained: `svg_font_database` is still used for image resources we
    rasterize ourselves with resvg (`<img src=*.svg>`, covers, etc.);
    `svg_text_falls_back_to_the_reader_font` and
    `svg_cover_text_is_drawn_with_the_reader_font` continue to cover it.
  - Verification: `inline_svg_text_is_visible_on_a_page`,
    `inline_svg_text_is_left_as_vectors`, and
    `inline_svg_uses_document_css_and_pattern_fills` all pass.

### 0.3 Workarounds still retained after the review

| Item | beta.8 review conclusion |
|---|---|
| W1 / K4 `<font size>` | Retained. Stylo 0.26's `from_html_size` still maps to keywords, and medium is still fixed at 16px; the `face` half was already unnecessary (unimplemented). |
| W2 pattern pre-rasterization | **Removed (2026-12-18)**: the cre-paint tiny-skia backend implements `Paint::Pattern` (transparent tile rasterization + repeat image), and `prepare_inline_svgs` no longer pre-rasterizes inline SVGs containing `<pattern>` with resvg. |
| W4 text-shadow | Retained. beta.8 still batches per line (`draw_line_text_shadows`); raster.rs's tile/off-page optimizations are still necessary. |
| W5 PushMaskLayer | **Implemented (2026-12-18)**: the tiny-skia backend implements a real mask layer (transparent layer + multiply back into the parent by Alpha/Luminance on pop) instead of approximating with a clip; fixes the sous-le-vent.epub black map page caused by `shape-rendering=optimizeSpeed`. |
| W6 tiny-skia backend capabilities | Retained; these were always our backend implementation, not an upstream blocker. |
| K1 `set_embedded_fonts` rebuilds font context | Retained. beta.8 still has no public API to disable/unregister document fonts (fontique has `unregister_font`, but blitz-dom does not expose it). |
| K2 U+FFFC | Retained. beta.8 still injects U+FFFC into inline layout text; `a526f67` only makes text copying skip pure inline-box ranges and does not change the text seen by `collect_lines` / `page_text`. |
| K5 subtree CSS scoping | Retained. Upstream still has no scoped stylesheet API. |
| K6 `@font-face` scanning / `local()` | Retained. beta.8 still does not expose a declared-font list; `Source::Local` still returns `None` directly (the TODO in net.rs remains). unicode-range is now handled upstream, so our CSS scanning needs no change. |
| K7 image size placeholder / `PlacedImage` | Retained. `NetHandler` is still bytes-only and ImageHandler decodes privately; the new image events do not provide a separate size/pixels API. |
| K8 ruby / MathML / page-break / table width/height / inline border | Retained. No corresponding upstream implementation in this range. **multicol**: upstream `6952488` is only basic block-children support (no fragmentation, no column-span / column-fill, pure inline containers still single-column); it can neither be consumed by our vertical paginator nor matches crengine's semantics of ignoring `column-*`, so `strip_multi_column_styles` stays. |
| K9 SVG document CSS propagation | Retained. `f76916a` only maps more SVG presentation attributes to CSS hints on the DOM; it does not pass the HTML document cascaded CSS into usvg parsing of inline SVG. |
| K10 SVG `<text>` hotspot exception | Removed (removed together with inline SVG text pre-rasterization). |

### 0.4 Tests and baseline

- `cargo test --workspace --all-features --no-fail-fast`: all pass (cre-lib 61
  lib + 117 integration + 3 scroll; all other crates pass; 6 ignored for
  golden).
- `cargo test --workspace --no-fail-fast` (default features): all pass.
- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-features
  --all-targets -- -D warnings`: pass.
- Golden master regenerated and committed for beta.8
  (`crates/cre-lib/tests/golden`): page counts / TOC / xpointers / text mostly
  unchanged; cjk-journey-west differed by 1 page in two settings after Parley
  0.14 / layout alignment (1970->1969, 1191->1190) plus page-boundary point
  shifts; other books kept their page counts. Changes come from glyph
  rasterization, device-pixel alignment, and small page-boundary offsets.
  `scripts/engine_golden.sh determinism` passed three identical runs.

---

## Historical record: beta.4 -> beta.6 (2026-11-28)

Date: 2026-11-28
Baseline: cre-rust `7ac886d` (pinned to main `ea07ee71` / anyrender `97d06af`
after beta.4) -> `483f929` (crates.io `blitz-*` beta.6 / anyrender 0.15.1);
note that beta.6's actual main HEAD was about two weeks ahead of our old pin
(as of 2026-11-28); newly added commits in that period were screened by
subject and none fixed the remaining workarounds.
Upstream history: local cargo git checkout `blitz ea07ee7`, `92b11f1b`
(2026-10-16 beta.4 version bump)..`ea07ee71` (2026-11-15, main HEAD at our
7ac886d pin), 181 commits; the beta.6 release package is on crates.io, and
main moved further ahead until 2026-11-28. anyrender used the local checkout
`97d06af` (our old pin) for comparison. Neither checkout has tags, but the
actual beta.6 source is the crates.io package; the correspondence was
confirmed from commit contents (`27f5c777`, `795cddd5`, `aa5be85`, etc. are all
in the beta.6 source).

Scope note: `beta.4 -> beta.6` means all changes between the crates.io beta.4
and beta.6 packages. At 7ac886d we pinned main 181 commits after beta.4
(`ea07ee71`), so the text below distinguishes "fixed in beta.6" from "fixed in
the main we pinned" - most fixes (such as text-shadow) were already active
before we upgraded to beta.6.

## Summary

Among these 181 upstream commits, two groups relate directly to our
workarounds:

1. **Already fixed in beta.6, our patches should be re-evaluated / can be
   cleaned up**: the `<font size/face>` attribute (upstream `27f5c777`), SVG
   patterns (upstream anyrender `aa5be85`, but our tiny-skia backend had not
   implemented drawing yet), `text-shadow` (upstream `795cddd5`, already in
   our pinned `ea07ee71`; our performance patch works alongside it),
   box-shadow geometry and CSS masks (landed with the anyrender 0.15 API).
2. **Still not fixed upstream, must be retained**: document font toggle (no
   font registry API), U+FFFC placeholder lines, subtree-scoped CSS, font list
   query / `local()`, streaming image size API, ruby/MathML/multicol/pagination,
   CSS rewrites for table width/height and inline border, SVG document CSS
   propagation (only partially covered), public SVG font database (still
   private), per-line text-shadow layer batching.

There is also a batch of **notable new upstream features**:
`mix-blend-mode`/`isolation`, `background-clip: text`, `-webkit-text-fill-color`,
CSS masks, SVG filters, `<details>`, Taffy float fixes, Stylo 0.24, usvg 0.50,
DevTools/CDP (irrelevant to the reader), and WPT tiny-skia/Skia backends (useful
test ideas).

---

## 1. Workarounds that can be cleaned up / should be re-verified

| # | Our workaround | Upstream fix commit | Assessment |
|---|---|---|---|
| W1 | `<font size=N>` -> inline `font-size` (`crates/cre-lib/src/lib.rs` `font_size_attributes_become_styles`, TODO at line 2743) | blitz-dom `27f5c777` "Map the font element's face and size attributes" (#1467); beta.6's `stylo/presentational_hints.rs:262,357` already contains `parse_font_face_attr` | **Partially removable**: upstream maps `size`/`face` to CSS, but converts from a 16px medium while our base is the reader font size (7 levels: upstream 54px vs our 48px). Before cleaning up, decide whether to accept browser semantics or keep reader font-size semantics; the `face` attribute half can basically be deleted |
| W2 | SVG `<pattern>` pre-rasterized with resvg into `<image>` (`prepare_inline_svgs` / `rasterize_unsupported_inline_svgs`, `7ac886d`, `619c4f6`) | anyrender `aa5be85` "Add pattern paint, and render SVG patterns" (#191); Blitz `84dec072` upgraded anyrender for SVG filters | **Basic fix landed, but our backend does not consume it yet**: beta.6's anyrender has `Paint::Pattern` and `cre-paint/src/lib.rs:2610` maps it; the `_ => {}` at `raster.rs:196-203` shows the tiny-skia rasterizer does not draw pattern tiles. After implementing tile drawing, the pre-rasterization half can be removed (keep document CSS propagation and SVG text rasterization) |
| W3 | box-shadow spread/radius/clip approximations (historical patch; 7ac886d already switched to upstream `BoxShadowGeometry`) | `cf70559a` (#1024), `fcdf67ae` (#1533) | **Completed by the 483f929 API adaptation**: `draw_box_shadow` now takes `box_shape/offset/spread/color/kind`; performance patch `87d3f85` is still our rasterizer optimization, not a correctness workaround; keep it |
| W4 | text-shadow region narrowing by `59f97ab`/`2b105ee` (per-line filter layer blurred the whole page) | `795cddd5` (#984, already in our pinned `ea07ee71`, also in beta.6) | **Fixes our performance issue, not an upstream bug**: upstream implements text-shadow and batches per line; our patch just keeps tiny-skia from blurring the whole page. The TODO at upstream `raster.rs:322` ("Blitz batches per line") still holds (beta.6's `text_decorations.rs` still batches per line); keep it |
| W5 | TODO for `Paint::Pattern` (`raster.rs:202`), PushMaskLayer clip approximation (`7ac886d`) | anyrender `aa5be85`, `abec906` (SVG masks), Blitz `a946a0a7` (CSS masks via mask layer) | **API is in place, implementation is owed**: `PushMaskLayer` was forwarded to `painter.push_mask_layer` in 483f929; real mask semantics depend on our backend, so the TODO should say "our backend" and no longer count as an upstream blocker |
| W6 | Early tiny-skia missing clip/filter/image/conic gradient and other capabilities (`b31a114`) | anyrender 0.15 ships filter region, AntiAliasing, pattern, etc. | **Not an upstream blocker**: these were always our backend's feature gaps, unrelated to versions; cannot treat `cre-paint` implementations as "waiting for upstream" and delete them |

## 2. Workarounds still retained (item by item, with upstream evidence)

| # | Workaround (location) | Why beta.6 still has no corresponding API |
|---|---|---|
| K1 | `set_embedded_fonts` rebuilds font context (`lib.rs:1110`) | Upstream beta.6 still has no API to unregister/forget document `@font-face` entries; beta.6 `net.rs` only registers |
| K2 | `collect_lines` skips U+FFFC placeholder lines (`lib.rs:1655`) and `page_text` strips U+FFFC (`text.rs:29`) | beta.6's `node/text.rs:53-76` still uses `INLINE_BOX_CHAR = '\u{FFFC}'` for inline boxes; upstream `50bf2f23` (aspect-ratio) and the Parley upgrade did not change this |
| K3 | `svg_font_database` + resvg rasterization of inline SVG `<text>` (`lib.rs:2489, 4333`) | beta.6's `util.rs` still only calls `load_system_fonts()`, and the font database is private; upstream only has `f5ea1caf` (font-stretch descriptor) and `3a146c66` (family fallback), nothing about exporting |
| K4 | `font_size_attributes_become_styles` and `absolute_font_size_keywords_become_px` (`lib.rs:2743, 2873`; both CSS paths in `net.rs:23-45`) | Upstream `27f5c777` maps the attribute but still uses a 16px medium, so reader font-size semantics differ; Stylo 0.24 still does not read medium from the document |
| K5 | Prefixing EPUB `[data-spine-id]` selectors (`cre-epub/src/lib.rs:1130`) | beta.6's `add_stylesheet_for_node` still only records the owner and does not scope it; there is no upstream implementation of scoped stylesheets |
| K6 | `@font-face` text scanning and `local()` filtering (`cre-book/src/fonts.rs:13,39`; `cre-lua/src/lib.rs:3583`) | beta.6's font registry is still private; the `font_faces_in` query, used status for `getFonts`, and local() support (`af14e07f` "skip unsupported source", not implementing local()) are all absent |
| K7 | Image-size placeholder SVG + `PlacedImage` drawing (`lib.rs:4631`, `docs/IMAGES.md:221`) | beta.6's `net.rs::ImageHandler` still accepts bytes only and decodes privately; upstream `50bf2f23` changed aspect-ratio, not LVImageSource-style size/pixels separation |
| K8 | `<ruby>` rewriting (`cre-book/src/ruby.rs`), MathML translation (`cre-mathml`), multicol stripping (`lib.rs:3225`), CSS `page-break-*` pagination (`page_breaks.rs`), table `width/height`->`min-width/min-height` (`lib.rs:3051`), inline border->block (`lib.rs:2894`) | beta.6 has no corresponding layout support when searching ruby/mathml/column/page-break; `9f9c8e32` only maps the `valign` presentation attribute, and `e3d360b7` maps cellspacing/cellpadding, not the CSS semantics of width/height |
| K9 | SVG document CSS propagation (`lib.rs:4192`) | Upstream `414b89b5` only maps overflow/transform presentation attributes of inline SVG, and `ea7cfe0e` maps SVG presentation attributes to CSS; neither passes **external document** cascaded styles into standalone SVG documents; `8228d15f` only writes namespace declarations |
| K10 | SVG `<text>` hotspot exception (keep vector to preserve links) (around `lib.rs:4365`) | No corresponding upstream API; tied to K3 |

## 3. Notable upstream features / behavior changes

### 3.1 Directly relevant to the reader (can be evaluated or borrowed)

- **First-class text-shadow support** (`795cddd5`, #984): absent in beta.4,
  present in beta.6; already combined with our performance patch. `text-shadow`
  can now be used safely for decoration in the reader.
- **`<font size/face>` presentation attributes** (`27f5c777`, #1467): mapped in
  beta.6; can be used to simplify W1 (but decide the font-size semantics
  difference first).
- **anyrender SVG pattern / filters / masks** (`aa5be85` #191, `84dec072`
  #1559, `abec906` #155, `a946a0a7` #1534): `Paint::Pattern` is already mapped
  in our `cre-paint`; SVG filters and CSS masks enter the scene command list
  via `PushMaskLayer`. To actually benefit, our tiny-skia backend needs pattern
  tile and mask layer drawing.
- **More complete SVG presentation**: `414b89b5` (overflow/transform),
  `ea7cfe0e` (SVG presentation attributes -> CSS), `d176ac4e` (clip to root
  viewport), `beaa796f` (isolated layer), `8228d15f` (namespace declarations).
  These may affect some cover rendering; run a corpus regression to confirm.
- **Robustness and CSS**: `9b9471f2` (lossy parse instead of panic for non-UTF-8
  pages), `9a93d470` (strip BOM/@charset from external CSS), `b6bb45c5`
  (case-insensitive link type), `3a146c66` (fall back to default serif when
  all font-family entries are unavailable), `af14e07f` (skip unsupported
  @font-face sources). `af14e07f` may relate to K6's "declared but unloadable
  fonts" list and is worth retesting.
- **Taffy float fix batch** (`16ebc293` #980, `aa983ec7` #1378, `8aca42fc`
  #1390, `93044891` #1377, `c70a012b` #1443, `752ed2e4` #1451, etc.),
  `3e3a96b8` (zero-size text not drawn), `ae774d7f` (compute computed
  width/height from unrounded layout sizes): may affect pagination results;
  the 7ac886d upgrade verification record shows float fixes were already
  confirmed at the beta.4 pin; beta.6 is the same main line, so no additional
  action.
- **Stylo 0.24 / parley 0.13 / usvg 0.50 / read-fonts 0.46 / skrifa 0.49**
  (`2288d67d`, `085114b3`, `7b72c22b`, `79f46393`, `a367c9ec`): 483f929's
  dependency deduplication already took these benefits; note that the `<font
  size>` difference mentioned in `7ac886d` comes from this (upstream uses a
  16px medium).
- **Weight simulation**: `6491729c`, `1299607b`, `656719ed`, `986a2dbd` adjust
  Vello/Apple embolden; we use our own tiny-skia backend, so not directly
  affected.

### 3.2 Less relevant to the reader but worth knowing

- `mix-blend-mode` / `isolation: isolate` (`6fca6308`), `background-clip: text`
  (`ac6f9f58`), `-webkit-text-fill-color` (`e5929f9e`), `<details>` `:open`
  (`53e9d81c`): all CSS/HTML newly supported in beta.6.
- CDP / DevTools (`a1670ef1`, `d6314502`, etc.), `parley_code_editor`
  (`60c3baff`): browser/editor direction, not needed by the reader.
- WPT added tiny-skia and Skia CPU backends (`e7cca1d3`, `ea07ee71`): useful as
  a reference for our rasterizer compatibility tests.
- `73ff15c0` DevtoolsProvider, `242eb067` js-framework-benchmark: irrelevant
  to the reader.

## 4. Item-by-item review of W1-W6 (2026-11-28 second verification)

The second verification did not just look at commit subjects; it checked the
actual beta.6 release source, the state of our backend implementation, and
existing fixtures:

- **W1 - cannot be deleted directly (semantic difference is real).** beta.6's
  stylo/presentational_hints.rs:357 does map font size to
  FontSize::from_html_size, but stylo-0.24.0's values/specified/font.rs:887
  turns it into a keyword and then converts from a fixed 16px medium; our
  font_size_attributes_become_styles converts from the reader font size
  (size=7: upstream 54px, ours 48px with an 18px base; locked down by the unit
  test font_tags_get_pixel_sizes_from_the_reader_size). Also, the face
  attribute is indeed covered by upstream, so that half can be deleted.
  Conclusion: keep the size rewrite, the face half can be deleted; decide the
  font-size semantics before deleting.
- **W2 - cannot be deleted yet.** anyrender 0.15.1's pattern.rs provides
  Pattern::scene/tile, pattern_raster_size, fill_pattern_tiles_with;
  anyrender_svg 0.16 already uses PatternCache to generate pattern brushes.
  But our cre-paint/src/raster.rs:196-206 still falls into the `_` branch for
  Paint::Pattern in fill, and stroke/glyph_run have no pattern branch; the
  green fixture (render_fixes.rs::inline_svg_uses_document_css_and_pattern_fills)
  relies on resvg pre-rasterization. To use the upstream solution, implement
  tile rasterization/caching in the tiny-skia backend first (helpers can be
  reused; not a one-line change), then run the fixture A/B. Conclusion: keep
  pre-rasterization; reclassify W2 from "not fixed upstream" to backend debt.
- **W3 - can be cleaned up, and already was.** beta.6's anyrender
  draw_box_shadow(box_shape, offset, spread, color, kind) and
  NonUniformRoundedRect::spread provide correct spread/rounded corners/clip; our
  483f929 already calls it directly. 87d3f85's region blur is a current-backend
  performance optimization, unrelated to upstream; keep it. No code left to
  delete.
- **W4 - cannot be deleted.** beta.6's
  blitz-paint/src/text_decorations.rs:647-671 explicitly still batches per line
  (draw_line_text_shadows), and raster.rs:1189's tiling/OffPage skipping is
  still necessary; 59f97ab's commit message records reducing a shadow page from
  74s to 1.2s. Upstream has not batched to element/paragraph level; keep it.
- **W5 - needs to be looked at in two parts.** The PushMaskLayer forwarding
  landed in 483f929; beta.6's blitz-paint/src/render/mask.rs uses
  push_mask_layer(MaskMode::Alpha/Luminance), while our raster.rs:269-280
  treats it as a clip: alpha mask is an acceptable approximation, luminance
  mask semantics are wrong. There is no CSS mask fixture in the local
  fixtures/EPUBs, so it does not fail immediately, but this is our backend debt
  and the upstream API is in place. The comment now points to this report's
  W2/W5; code stays.
- **W6 - cannot be deleted.** b31a114 filled in missing clip/filter/image/
  box-shadow and other implementations in our tiny-skia backend; anyrender 0.15
  only provides recording/commands/helpers, not replay. The WPT runner released
  in beta.6 even added a tiny-skia backend (e7cca1d3), showing these backend
  capabilities still have to be implemented by each backend. Keep.

Verification evidence: read-only inspection of beta.6 crates.io source,
anyrender 0.15.1 / anyrender_svg 0.16 APIs, local `cargo test -p cre-lib --lib
font_size_tests / inline_svg_tests`, `cargo test -p cre-lib --test svg_text`,
`cargo check -p cre-paint -p cre-lib --all-features`, the dependency path of
the green fixture
render_fixes.rs::inline_svg_uses_document_css_and_pattern_fills, and cargo git
old pin..HEAD on both checkouts is 0 commits (the beta.6 release matches the
upstream code at our old pin). No workaround was temporarily deleted and no
rendering code was changed.

Net conclusion: W3 is cleaned up; W1 only has the face half removable (needs a
semantic decision first); W2/W5/W6/W4 are all our own implementation debt or
performance patches and cannot be deleted just because upstream upgraded.

## 5. Suggested follow-ups (no code changed this time)

1. `docs/REVIEW.md` R42 is closed; this report is that inventory; the stale
   reference in cre-lib/Cargo.toml already points to this report.
2. Code `TODO(upstream)` items were updated: W2/W5 blockers changed from
   "upstream has no API" to "our backend has not implemented it"; W1's
   remaining point is the font-size semantics choice; K1-K10 stay.
3. To delete the W1/W2 patches, add comparison tests first: the `<font size=7>`
   and pattern SVG fixtures are already in the repository (`font_size` unit
   tests, the pattern fixture in `tests/...`); do an A/B render with beta.6
   directly.
4. Run one local 37-book corpus regression for beta.6's SVG presentation
   attributes and `link type` fixes to confirm there are no new page-count or
   blank-page changes.

## Appendix: commit index

Ours: `7ac886d` (beta.4 pin + main upgrade adaptation), `483f929` (beta.6
release + anyrender 0.15 API adaptation), `619c4f6` (SVG CSS/pattern
workaround), `5581a14` (SVG font database), `7014fa3`/`6c5ecda` (image
placeholder), `aebffcb`/`753d458` (font list), `59f97ab`/`2b105ee` (text-shadow
performance), `f061d1d` etc. (ruby), `ee2f376` (table fixture).

Upstream: `92b11f1b` (beta.4 bump)..`ea07ee71` (main HEAD at the beta.4 pin),
key commits: `27f5c777`, `aa5be85` (anyrender), `795cddd5`, `cf70559a`,
`a946a0a7`, `6fca6308`, `ac6f9f58`, `e5929f9e`, `9b9471f2`, `9a93d470`,
`3a146c66`, `af14e07f`, `414b89b5`, `ea7cfe0e`, `7b72c22b`, `2288d67d`,
`e7cca1d3`.

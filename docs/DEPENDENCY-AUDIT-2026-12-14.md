# cre-rust External Dependency Audit and Slimming Proposals (2026-12-14)

Subject: HEAD `0deec0b` (`docs: rewrite README around the engine seam`), 15
workspace crates.
Method: reachability simulation on the full `cargo metadata` resolve graph
(banning each direct dependency in turn and counting how many packages remain
reachable), each crate's `Cargo.toml` plus upstream crates' feature and
dependency declarations in the registry, source-usage greps,
`docs/blitz-beta6-workaround-review.md` (existing conclusions such as W2/K3),
and git history. No code was changed.

## Execution status

The first tier landed (2026-12-14, one commit each):

| Commit | Content | Direct declaration change | Lockfile change |
|---|---|---|---|
| `2c1cbad` | Remove cre-book's dead `libc` declaration | -1 | None (libc still used by cre-lib/cre-lua) |
| `88d5eb5` | Two PNG encoders switched to `image::codecs::png::PngEncoder`; remove cre-engine-api/cre-lib `png` declarations | -2 | None (png still pulled in by image/blitz-dom) |
| `a842b47` | Consolidate anyhow/base64/percent-encoding/url/roxmltree/memmap2/image/zip into `[workspace.dependencies]` | 26 declaration sites normalized to 8 workspace entries | Byte-identical (package set 314 -> 314) |
| `ae83be5` | Second tier: migrate ttf-parser to skrifa (glyph outlines / ink bounds / MATH metrics / font names) | -1 | 314 -> 313 (skrifa was already in the graph) |

Verification: `cargo check --workspace --all-targets`, `cargo fmt --check`, and
clippy clean across the workspace; `cargo test --workspace` all green; added
the `encode_png_roundtrips_rgba_pixels` regression test. The second-tier
ttf-parser migration also landed: A/B renders of ten pages are byte-identical
(including CFF fonts and CJK fallback), the golden failure set matches the
baseline exactly, and deslop-please and D1 checks pass. The third tier was not
touched.

## Summary of conclusions

"Reducing the number of external dependencies" has three different metrics and
they must be kept apart, or large amounts of work go to waste:

1. **Direct declarations**: how many external crate names are written in the
   workspace - **30 distinct names**.
2. **Lockfile packages**: distinct packages (name + version) resolved in
   `Cargo.lock`, including dev/build and all platforms - 299 packages / 292
   names.
3. **Packages actually compiled into a given target binary**: the default
   Kindle (armv7) build only compiles a subset.

Core finding: **removing most direct declarations does not shrink the
lockfile**, because transitive dependencies such as blitz-dom, image and usvg
already pull the same package in (verified by per-dependency simulation in the
table below). There are mainly three ways to actually reduce the total:

- Remove direct dependencies that are truly unused or own an exclusive subtree
  (`libc` is definitely dead; regex/zip/lz4/comrak and others own small
  exclusive subtrees);
- Turn off upstream features (blitz-dom's `woff`, `text-transform-icu`, making
  comrak optional, etc.);
- Deal with the dev-only proptest subtree (18 packages).

The largest part is not in our own declared dependencies: **cre-engine-blitz
alone owns 124 / 277 names (45%)** (stylo, parley, icu_*, html5ever,
cssparser, taffy, etc.). That can only be slimmed upstream in blitz itself, or
later replaced by an alternative engine built on cre-engine-api; it cannot be
touched in the short term.

## Baseline numbers (HEAD 0deec0b)

Reachable external packages on the `cargo metadata` resolve graph by edge kind
(merged across all platforms, the usual metric for "total"):

| View | External packages (name+version) | Distinct names |
|---|---:|---:|
| normal | 262 | 258 |
| normal + build | 281 | 277 |
| normal + build + dev (= full lockfile) | 299 | 292 |

Filtered by target (`cargo tree --target ... -f "{p}"`, including the 15
workspace crates; subtract them to get external):

| Target | normal | normal+build | +dev |
|---|---:|---:|---:|
| x86_64-linux | 330 packages / 234 names | 355 / 253 | 374 / 266 |
| armv7-linux (Kindle) | 328 packages / 232 names | 353 / 251 | 372 / 264 |

The dev-only exclusive set is 18 packages / 15 names, all from cre-lib's one
`proptest` chain: proptest, rand 0.10, rand_core 0.10, rand_xorshift, bit-set,
bit-vec, chacha20, cpufeatures, errno, getrandom 0.4, linux-raw-sys, r-efi,
rustix, rusty-fork, tempfile, unarray, wait-timeout, quick-error 1.2.

Duplicate versions exist for only 7 names (all caused by the upstream
ecosystem; pins cannot remove them locally, see below): miniz_oxide (0.8 pulled
in by png/fdeflate, 0.9 by flate2), roxmltree (0.20 by
simplecss/fontconfig-parser, 0.21 by us and fontique/usvg), quick-error (1 by
rusty-fork's dev chain, 2 by image-webp), rand (0.8 by bumpalo/crossbeam etc.,
0.10 by the proptest dev chain), rand_core, syn (2 and 3), synstructure (0.13
and 0.14).

## Simulation results: "how much does removing one direct dependency save"

Method: cut every edge from workspace crates to that name in the resolve graph
and count how many packages remain reachable (normal+build metric, baseline
281 packages / 277 names). This answers "does removing the declaration reduce
the total at all":

| Direct dependency | Package count change after removal | Exclusive names carried away | Notes |
|---|---:|---|---|
| comrak | -9 | comrak, caseless, entities, fearless_simd(_macros), finl_unicode, memchr-n, typed-arena, unicode-normalization | cre-markdown owns a small exclusive subtree |
| mlua | -8 | mlua, mlua-sys, mlua_derive, bstr, cc, find-msvc-tools, pkg-config, shlex | LuaJIT is core to the product and cannot be removed (see below) |
| regex | -4 | regex, regex-automata, regex-syntax, aho-corasick | memchr is still pulled in by others |
| zip | -3 | zip, arbitrary, derive_arbitrary | arbitrary enters the lockfile via zip's fuzzing target dependency too |
| lz4_flex | -2 | lz4_flex and 1 other | Only two call sites in chunk.rs |
| resvg (direct declaration) | -2 | resvg, rgb | usvg is still pulled in by blitz's svg feature, so no net reduction |
| anyhow | -1 | anyhow | Used in 29 files; removing it means changing error types everywhere, benefit/cost is badly asymmetric |
| ttf-parser | -1 | ttf-parser | Only used by two of our crates (see migration proposal) |
| jpeg-decoder | -1 | jpeg-decoder | Used for memory-saving DCT-scaled decoding; removing it hurts Kindle memory (see below) |
| base64 / percent-encoding / url / roxmltree / image / png / libc / memmap2 / read-fonts / kurbo / peniko / tiny-skia / anyrender / parley | 0 | None | Already pulled in transitively by blitz-dom, image, usvg, parley, etc.; removing the direct declaration does not change the total |

Whole-subtree simulation (not a single direct dependency):

| Hypothesis | Names saved | Cost |
|---|---:|---|
| Don't compile cre-engine-blitz at all (disable engine-blitz feature) | 124 | No replacement engine; HTML books cannot render. Theoretical only |
| Remove usvg+resvg together | 13 | Both blitz's svg feature and our SVG rasterization stop working (see resvg section) |
| Disable blitz-dom `woff` | 3 (wuff, brotli-decompressor, alloc-no-stdlib) | WOFF fonts inside EPUB stop working |
| Disable blitz-dom `text-transform-icu` | 2 (icu_casemap, icu_casemap_data) | Non-ASCII CSS text-transform stops working |
| Don't compile comrak/cre-markdown | 9 (same as above) | Markdown format unavailable |

Note: the rows cannot simply be added together; subtrees overlap. Use the
per-item simulations above for actual gains.

## Item-by-item assessment

### Definitely removable (dead code)

**`libc` in cre-book is completely unused.** Grepping `libc` in cre-book's
`src/` gives zero hits; it was a leftover declaration carried over during the
S3 refactor (commit `2750d6d`, moving chunk budgets into cre-book). `cargo
check -p cre-book` passes. Removing it cuts direct declarations by 1 (libc
remains in the lockfile for real uses in cre-lua/cre-lib:
`lib/process_memory.rs` uses malloc_trim/sysconf, cre-lua uses malloc), zero
risk.

### Removing the declaration does not shrink the total, but is worthwhile hygiene

These reduce direct declarations and maintenance surface, but not lockfile
package count; do not overestimate the gain if "total" is the goal:

- **`png` (direct declarations in cre-engine-api and cre-lib)**: only the
  encoder side is used, four lines of `png::Encoder` per site to write pixels
  as PNG bytes. Both crates already depend directly on `image`, so switching
  to `image::codecs::png::PngEncoder` removes both declarations.
- **`percent-encoding`**: 9 files use only one function,
  `percent_decode_str`. A hand-written percent decoder is about 20 lines, but
  its semantics matter (does not treat `+` as space, keeps invalid sequences
  unchanged, decodes to bytes then lossy-converts). Total gain is 0 (url
  always carries it); an optional purity item, not worth the regression risk
  on its own.
- **`base64`**: used for FB2 embedded images and data URI decoding. Hand-written
  base64 is a classic bug-prone area and the total gain is 0; **do not
  hand-write it**, keep the declaration.
- **`url`**: light usage (`Url::parse`, `from_directory_path`, and
  `fetch(&url::Url)` trait signatures in cre-engine-api). cre-book already
  has its own normalize_path, so replacing path normalization is feasible, but
  the trait signature is bound to the `url::Url` type; changing the port API
  would ripple into the Blitz adapter layer, and total gain is 0 (pulled in by
  blitz-dom). Not worth it.
- **`roxmltree`**: used by the EPUB TOC (22 sites), FB2 (9 sites), and
  blitz's MathML (2 sites). Hand-writing an XML parser for real-world books is
  high risk (entities, namespaces, malicious input see REVIEW R43), and total
  gain is 0 (fontique/taffy/usvg pull 0.21, simplecss pulls 0.20). Keep it.

### Small items with real total gains (evaluate in order)

1. **proptest dev subtree (-18 packages / -15 names, dev scope only)**: it
   only supports one 200-case property test in
   `cre-lib/src/pagination/windows.rs`. A 30-line deterministic
   pseudo-random harness (xorshift + fixed-seed loop) can cover the same
   invariant, at the cost of losing proptest's automatic failure shrinking.
   Pagination window invariants are a historic hotspot for bugs (P0-P5
   refactor); weigh the test value before replacing.
2. **comrak (-9, only if cre-markdown is not compiled at all)**: cre-markdown
   already sets `default-features = false`, but comrak itself still owns a
   whole phf family (build-time), entities, caseless, finl_unicode,
   typed-arena, etc. - 9 names. Behind 218 lines of glue code is a full
   CommonMark/GFM parser (footnotes, tables, task lists and other extensions
   are enabled in md_options); hand-writing a subset parser is unreliable.
   **The suggested reduction is at the product level**: make cre-lib's
   dependency on cre-markdown an off-by-default feature (Kindle builds omit
   Markdown; desktop/tool builds enable it), saving 9 names in the actual
   shipped binary while the lockfile stays the same.
3. **lz4_flex (-2)**: used at only two call sites in
   `cre-lib/src/pagination/chunk.rs` (`compress_prepend_size` /
   `decompress_size_prepended`) to compress resident chunk HTML for memory.
   The repo already has flate2/zlib-rs in the graph via zip; switching to a
   fast flate2 level could theoretically replace it and save 2 names, but the
   comment explicitly says it was chosen as a "fast block compressor". Before
   switching, measure chunk-load latency and memory on Kindle-class devices;
   do not swap blindly.
4. **zip (-3)**: EPUB container parsing, 47 use sites. A hand-written ZIP
   reader (central directory + stored/deflate, reusing flate2) is technically
   feasible, but EPUB is a core format and must handle truncated/malicious
   zips (R43 records the test gap); saving 3 names is not worth that risk
   surface. Keep it unless "total" trumps everything.
5. **ttf-parser -> skrifa (-1, done in `ae83be5`)**: cre-paint outline
   drawing, cre-engine-blitz ink bounds and MathML metrics/font names all
   moved to skrifa (the same version parley already uses), removing ttf-parser
   from the graph. Ten-page A/B renders are byte-identical; see "Font parsing
   for glyphs" in `docs/ENGINE_PORT_NOTES.md`.

### Feature-level trims (no direct dependency change, disable upstream toggles)

- **blitz-dom `woff` (-3)**: WOFF is one of the common formats for fonts
  embedded in EPUB; disabling it makes such books fall back to system fonts.
  3 packages for one format is not a good trade.
- **blitz-dom `text-transform-icu` (-2)**: disabling it degrades CSS
  `text-transform` for non-ASCII (e.g. German ss, Turkish i). The project
  deliberately keeps the full ICU family for line breaking
  (icu_segmenter/properties are non-optional blitz-dom dependencies, about 20
  packages, cannot touch), so risking behavior change for 2 casemap packages is
  not worthwhile.
- **blitz-dom `complex-scripts`, `floats`, `svg`**: complex-scripts drives
  parley_engine's complex-script shaping (Arabic, Indic scripts); svg drives
  usvg/svgtypes/png. All are rendering capabilities in use; do not disable.
- **Image format set**: currently png/jpeg/gif/webp/bmp are repeated in four
  places (cre-book, cre-engine-api, cre-lib, cre-paint). Per format:
  gif -> gif+color_quant+weezl, webp -> image-webp (+quick-error 2), jpeg ->
  zune-jpeg+zune-core, png -> png+flate2 chain. But resvg's `raster-images`
  also brings gif/image-webp/zune-jpeg, so deleting our format toggles
  **saves no packages**. What is actually worth doing is consolidating that
  duplicated configuration into `[workspace.dependencies]` (matching the
  existing regex practice) to prevent drift. Disabling formats only pays off
  when a format disappears from every path, which is not true today.
- **resvg `raster-images`**: the Cargo.toml comment already records the
  measurement - EPUB covers are often "a JPEG inside an SVG envelope";
  disabling it leaves covers blank. Keep it.
- **ttf-parser default features**: it enables glyph-names, variable-fonts,
  apple-layout and opentype-layout by default, while our usage only needs
  basic parsing, the name table, outlines and bounds. Setting
  `default-features = false` plus explicitly keeping what is needed shrinks
  the compile surface (package count unchanged); decide after measuring. Should
  be handled together with the ttf-parser migration.
- **vello-cpu (optional, well isolated)**: with the feature off it is not in
  the default graph; the difference between `--all-features` and the default
  build is only 6 new packages (anyrender_vello_cpu, vello_cpu, glifo,
  guillotiere, thiserror x2). It is the experimental backend controlled by
  `CRE_VELLO_CPU=1` (see docs/KINDLE.md). If the backend is no longer wanted,
  removing it saves 6 lockfile packages; if the experimental path should stay,
  the current setup is already minimal. This trade-off needs your decision.

### Explicitly not recommended (breaks functionality, mostly saves no total)

- **mlua / LuaJIT (the -8 temptation is largest, but it cannot be removed)**:
  the whole reason cre-lua exists is compatibility with the KOReader Lua
  ecosystem. Removing the `module` feature's mlua_derive and switching to the
  raw mlua-sys C API would mean rewriting the entire FFI layer (doc/settings/
  text method sets), weeks of work. bstr/cc/pkg-config/shlex are mlua-sys's
  build dependencies for building LuaJIT on Linux and come with mlua.
- **regex (cannot be removed)**: the workspace comment already argues for
  keeping the Unicode tables - cre-lua compiles search patterns typed by the
  reader, `\p{Han}` must work and `\w` must match CJK; disabling them saves
  only 352 KiB and silently changes matching semantics. cre-book's preprocess
  and cre-lib's svg.rs have a dozen other internal regexes that could be
  hand-rolled, but search and Lua checkRegex are user-visible features; regex
  has to stay regardless, and hand-writing the internals merely adds
  maintenance surface with zero total gain.
- **blitz itself (124 names)**: stylo, parley, icu, html5ever/xml5ever,
  cssparser, selectors, taffy, fontique, skrifa, etc. are the minimal complete
  set for an HTML layout engine. cre-engine-api already decouples upper layers
  from the engine, but there is no second engine implementation yet. Any
  "drop blitz" discussion is really a "replace the layout engine" project, not
  dependency cleanup. Likewise removing direct declarations of
  kurbo/peniko/tiny-skia/anyrender/parley is meaningless - their types already
  leak into cre-engine-api's public signatures and are pulled in transitively
  by blitz/anyrender.
- **jpeg-decoder (-1)**: cre-paint uses it for DCT-scaled decoding at the draw
  size; the comment records the memory problem of "a 1443x2048 photo decoded
  to 11 MB RGBA then downscaled", and image's zune-jpeg has no equivalent
  API. Removing it trades Kindle memory for one package; not worth it.
- **anyhow (-1)**: 11 crates use Result/Context/bail. Switching to Box<dyn
  Error> would touch 29 files and lose context chains for a total reduction of
  1. Only consolidate it into workspace.dependencies to prevent version drift
  (currently each crate writes `"1"`; whoever upgrades first silently forks). 

### The resvg / usvg relationship (special note)

An easy misjudgment: removing the direct resvg declaration does **not** make
usvg disappear, because blitz-dom's `svg` feature and blitz-paint's
anyrender_svg both depend on usvg 0.50 (this is exactly the "usvg is already in
the graph, we only pay for the renderer itself" note in Cargo.toml).
Simulation: removing the direct resvg declaration saves only 2 names (resvg,
rgb). Removing the whole line (-13) requires also disabling blitz's svg and
moving SVG-as-image, inline SVG text, and pattern pre-rasterization
(blitz-beta6-workaround-review W2/K3) into cre-paint's own implementation -
W2 is already on record: anyrender's pattern API is in place, the debt is our
tiny-skia backend lacking tile drawing. After implementing that, half of the
resvg pre-rasterization can go, but the SVG text font database
(svg_font_database directly exposes resvg::usvg::fontdb types) and cover
rasterization still keep usvg around. **Conclusion: -2 direct declaration is
the upper bound for resvg, and it is only worth doing after landing pattern
tiles in cre-paint and passing the fixtures.**

## Duplicate versions: 7 names

| Name | Versions | Pulled in by |
|---|---|---|
| miniz_oxide | 0.8.9 / 0.9.1 | png 0.18 (via fdeflate) / flate2 |
| roxmltree | 0.20 / 0.21 | simplecss, fontconfig-parser / us, fontique, taffy, usvg |
| quick-error | 1.2.3 / 2.0.1 | rusty-fork (proptest dev chain) / image-webp |
| rand | 0.8 / 0.10 | bumpalo, crossbeam, etc. / proptest dev chain |
| rand_core | 0.6 / 0.10 | rand 0.8 family / rand 0.10 |
| syn | 2 / 3 | old-generation proc-macro crates / new generation |
| synstructure | 0.13 / 0.14 | old derive macros / new derive macros |

Locally only the proptest chain's quick-error 1, rand 0.10 and rand_core 0.10
can be removed (dev scope). The rest are upstream release-cadence issues;
neither `cargo update` nor pins can cross them.

## Recommended execution order (by certainty of gain / risk)

**First tier (zero or very low risk, do first):**

1. Remove cre-book's dead `libc` declaration (direct -1, lockfile unchanged).
2. Move the two `png` declarations to `image`'s PngEncoder (direct -2,
   lockfile unchanged).
3. Consolidate repeated version constraints for anyhow, base64, image, png,
   percent-encoding, roxmltree, url, zip, memmap2, etc. into
   `[workspace.dependencies]` (prevent drift, matching regex). Also unify the
   zip declaration style between cre-lib dev and cre-epub normal.

**Second tier (small real gains, small validation needed):**

4. ttf-parser: first check which sub-features are actually needed with
   `default-features = false`; then move engine-blitz metrics/name queries to
   read-fonts and cre-paint outlines to skrifa, removing ttf-parser entirely
   (-1 name, run render regression).
5. lz4_flex -> flate2: first measure chunk-load latency and memory on a real
   or emulated Kindle; switch only if it meets the bar (-2 names).

**Third tier (product/test strategy decisions, need your call):**

6. Whether to replace proptest with a deterministic pseudo-random harness (-18
   dev packages).
7. Make cre-markdown an off-by-default feature so Kindle builds omit it (-9
   names in the real binary).
8. Keep or remove the vello-cpu experimental backend (remove: -6 lockfile
   packages; keep: status quo).
9. Whether to disable blitz-dom's woff / text-transform-icu (-3 / -2
   respectively, in exchange for feature degradation; not recommended).

**Do not do:** hand-write base64/XML/ZIP, hand-write scanners for internal
regexes, remove mlua/regex/blitz, or disable image formats to save packages (no
gain).

## Quantitative expectations

If only tiers 1 and 2 are done: direct declarations 30 -> about 26 names;
lockfile normal+build 277 -> about 274 names (ttf-parser and lz4_flex leave the
graph); if proptest is also handled, dev 292 -> 274. Beyond that, every step
costs functionality: optional comrak saves -9 on the shipped binary;
woff/text-transform-icu save -3/-2 each; the resvg line saves -2 (after
pattern lands); and blitz's 124 names are out of reach until the engine is
replaced.

In a different frame: the current Kindle build actually compiles about 232
external names, of which about 124 come from the blitz subtree, about 30 from
our direct declarations, and the rest from shared transitive layers. **The
total dependency count of this project is dominated by one decision: "use
blitz as the layout engine"; all other cleanup together is single digits.**
If the goal is an order-of-magnitude reduction, the only path is evaluating an
alternative engine or pushing blitz upstream to trim features; if the goal is
cleaning up corners, tier 1 takes half a day.

## Reproduction

```bash
cd ~/src/cre-rust
cargo metadata --format-version 1
cargo tree --target armv7-unknown-linux-gnueabi --edges normal,build,dev -f "{p}" --prefix none | sort -u
cargo tree -d
```

Each "how many remain after removal" figure was obtained by cutting edges in
the resolve graph and counting reachability; all -N values in this document
come from that and the exclusive sets were rechecked item by item.

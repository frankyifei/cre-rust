# cre-rust Monomorphization Audit (2026-12-14)

Target: `target/release/libcre_lua.so` (host x86-64 release, built after HEAD
`ae83be5`).
Method: collect every symbol in the text sections with `nm --defined-only
--size-sort -S`, parse the defining crate and the instantiating crate from Rust
v0 mangling, and sum by symbol size. Then strip the trailing instantiating
crate to obtain the symbol "shape" and count how many crates hold a copy of the
same generic code. The scripts live in the session outputs (`mono_v2.py`,
`mono_shapes.py`); commands are at the end.

Scope and limitations:

- Only function sizes in the symbol table are counted, not data sections;
  functions split into hot/cold parts are counted separately.
- The "instantiating crate" is the last crate reference in the symbol. When a
  function signature ends in another crate's type this can misattribute a
  symbol (for example some taffy instances are booked under core), so the
  per-crate breakdown has some noise; the totals and the "defining crate"
  view are unaffected.
- "Extra copies" = total bytes of the same shape minus the largest copy, which
  is an upper bound: identical shapes generated in different optimization
  contexts are not necessarily byte-identical.
- The Kindle `.so` is stripped and cannot be split per symbol. This uses the
  host build to inspect the composition; the absolute numbers on armv7 differ,
  but the relative proportions match.

## Overview

| Metric | Value |
|---|---:|
| `.text` total size | 16,361 KiB |
| Symbols attributable to a defining crate | 16,337 KiB (99.9%) |
| Bytes instantiated outside the defining crate (cross-crate monomorphization) | **9,623 KiB (58.8%)** |
| Bytes where the same symbol shape appears in >1 crate | 8,392 KiB |
| Of which "extra copies" (excluding the largest copy) | **4,045 KiB (24.7%)** |

By category (cross-crate bytes):

| Category | Cross-crate bytes |
|---|---:|
| std / core / alloc | 3,882 KiB |
| Layout engine and style (stylo, blitz, html5ever, taffy, etc.) | 2,623 KiB |
| Image decoders (image-webp, zune-jpeg, image, png, gif) | 1,276 KiB |
| Generic containers such as hashbrown / smallvec | 677 KiB |
| Fonts and text (read-fonts, skrifa, parley, fontique, harfrust) | 468 KiB |
| Regex (regex, regex-automata, aho-corasick, memchr) | 221 KiB |
| Workspace crates in this repository | 140 KiB |
| Other | 336 KiB |

## Breakdown by defining crate

`cross` = bytes instantiated in other crates; `self` = bytes instantiated by
the defining crate itself; `crates` = number of other crates containing that
crate's code. Sorted by `cross` descending, showing crates at >=20 KiB.

| Defining crate | cross | total | self | crates | Main instantiators (KiB) |
|---|---:|---:|---:|---:|---|
| core | 2908 | 3045 | 138 | 99 | style:891, blitz_dom:537, alloc:242, cre_lib:175, cre_lua:118, usvg:104 |
| style (stylo) | 1370 | 3028 | 1658 | 15 | core:610, alloc:440, blitz_dom:260, cssparser:23, selectors:13 |
| alloc | 773 | 786 | 13 | 93 | core:171, style:110, blitz_dom:82, cre_lib:48, blitz_html:19 |
| image_webp | 548 | 634 | 86 | 7 | image:97, resvg:96, cre_book:95, anyrender_svg:95, cre_engine_api:95, blitz_dom:68 |
| taffy | 490 | 516 | 26 | 3 | blitz_dom:318, core:156, stylo_taffy:17 |
| hashbrown | 413 | 414 | 1 | 33 | std:69, core:63, blitz_dom:61, cre_lib:44, rustc_hash:20 |
| zune_jpeg | 353 | 399 | 46 | 7 | image:108, resvg:89, cre_engine_api:39, anyrender_svg:39, cre_book:38, blitz_dom:37 |
| smallvec | 235 | 235 | 0 | 26 | core:98, blitz_dom:37, style:34, cre_lib:11, skrifa:10 |
| image | 217 | 247 | 30 | 6 | blitz_dom:53, core:40, cre_book:39, cre_engine_api:39, anyrender_svg:38 |
| std | 200 | 342 | 142 | 38 | core:40, jpeg_decoder:30, cre_lib:27, blitz_dom:20, read_fonts:11 |
| cssparser | 192 | 213 | 21 | 6 | style_traits:148, core:21, style:18 |
| read_fonts | 160 | 477 | 317 | 8 | skrifa:66, font_types:36, usvg:16, harfrust:15, core:13, blitz_dom:13 |
| html5ever | 138 | 147 | 9 | 2 | blitz_html:136 |
| memchr_n | 135 | 163 | 28 | 2 | fearless_simd:68, core:67 |
| parley | 117 | 126 | 9 | 4 | blitz_dom:83, cre_lib:22, core:11 |
| style_traits | 96 | 96 | 0 | 4 | alloc:43, style:30, core:21 |
| cre_lib | 92 | 326 | 234 | 4 | cre_engine_blitz:42, cre_lua:34, cre_engine_api:15 |
| selectors | 81 | 88 | 7 | 6 | blitz_dom:34, style:32, core:8 |
| blitz_paint | 73 | 114 | 41 | 3 | cre_lib:63, style:8 |
| png | 60 | 98 | 38 | 7 | cre_engine_api:21, tiny_skia:8, blitz_dom:8, anyrender_svg:7, image:7 |
| blitz_dom | 53 | 456 | 403 | 9 | style:19, taffy:10, stylo_taffy:8, blitz_traits:8 |
| jpeg_decoder | 47 | 82 | 36 | 2 | cre_paint:45 |
| skrifa | 44 | 246 | 202 | 7 | read_fonts:23, parley_engine:5, blitz_dom:4, cre_engine_blitz:3 |
| xml5ever | 43 | 47 | 4 | 2 | blitz_html:40 |
| usvg | 42 | 342 | 300 | 7 | core:29, svgtypes:5, read_fonts:4 |
| regex_automata | 37 | 275 | 239 | 5 | core:16, regex_syntax:8, cre_lib:4, cre_book:3 |
| servo_arc | 34 | 34 | 0 | 6 | style:18, core:14 |
| harfrust | 33 | 443 | 410 | 3 | read_fonts:17, core:14 |
| brotli_decompressor | 32 | 43 | 11 | 2 | wuff:32 |
| fontconfig_parser | 31 | 62 | 31 | 3 | fontdb:14, std:10, core:7 |
| anyhow | 31 | 32 | 2 | 8 | cre_lib:8, cre_fb2:6, cre_lua:5, cre_epub:4 |
| parley_engine | 28 | 48 | 20 | 2 | blitz_dom:17 |
| icu_segmenter | 27 | 39 | 13 | 5 | parley_engine:13, core:6, blitz_dom:5 |
| cre_book | 23 | 145 | 122 | 3 | cre_lua:22 |
| tendril | 23 | 26 | 3 | 5 | blitz_html:19 |
| zip | 21 | 24 | 3 | 3 | cre_epub:16 |
| imagesize | 19 | 21 | 2 | 1 | core:19 |
| aho_corasick | 18 | 148 | 130 | 2 | core:11, regex_automata:7 |
| regex_syntax | 17 | 177 | 160 | 3 | core:16 |
| svgtypes | 16 | 46 | 30 | 1 | core:16 |
| gif | 16 | 22 | 6 | 7 | resvg:6, image:4, cre_book:3 |
| thin_vec | 15 | 15 | 0 | 4 | style:7, blitz_dom:7 |
| fontique | 14 | 45 | 32 | 6 | blitz_dom:5, parley:2, parley_engine:2 |
| zune_core | 13 | 13 | 0 | 7 | 1-2 per consumer |
| fdeflate | 13 | 32 | 19 | 2 | blitz_dom:7, cre_engine_api:7 |
| flate2 | 10 | 11 | 1 | 6 | usvg:6, cre_engine_api:2 |

Smaller entries (<10 KiB): roxmltree, cre_engine_blitz, memchr,
cre_pdb, stylo_taffy, icu_casemap, rayon_core, data_url, cre_epub, indexmap,
regex, lz4_flex, url, kurbo, comrak, etc., about 150 KiB in total. `comrak` has
a total of 234 KiB, but almost all of it (231 KiB) is inside its own crate;
only 4 KiB is cross-crate.

## Image decoders: how many copies exist

This is the full answer to "why is webp so large", and the only cluster whose
waste is purely from duplication.

| Format | Total bytes | Copies | Extra copies | Main functions (copies, total/extra) |
|---|---:|---:|---:|---|
| image-webp | 634 KiB | 7 | 455 KiB | VP8 decoder x7 (269K/221K), VP8L lossless x7 (197K/164K), WebP container x6-7 |
| zune-jpeg | 399 KiB | 7 | 247 KiB | decode main loop x6 (171K/139K), YUV/upsample x7 (121K/79K) |
| image (generic layer) | 247 KiB | 6 | 144 KiB | ImageReader/decode dispatch, 5 copies of each of 5 functions |
| png | 98 KiB | 7 | 33 KiB | decoder/encoder 6-7 copies |
| gif | 22 KiB | 8 | 9 KiB | very small, ignorable |
| jpeg-decoder (cre-paint only) | 82 KiB | 3 | 7 KiB | mostly one copy in cre_paint:45K |

Instantiators (same for image-webp / zune-jpeg): `image` itself, `resvg`,
`anyrender_svg`, `blitz_dom`, `cre_book`, `cre_engine_api`, plus
`image-webp`/`zune-jpeg` themselves. `cre_paint` is not in the list because it
goes through `image::load_from_memory` (a non-generic entry point, so the code
is instantiated once inside the `image` crate) - the right way to avoid copies.

## Conclusions and options

1. **Monomorphization accounts for nearly 60% of `.text` (9.6 MB), and about a
   quarter (4.0 MB) of that is duplicate copies of the same shape.** This is
   the normal result of Rust generics without LTO/ICF, not a bug.
2. **The largest contributors are std/core/alloc (3.9 MB) and stylo/taffy
   (2.6 MB)**, inherent to the language and upstream architecture; local code
   changes cannot reduce them without link-time ICF/LTO.
3. **Image decoders (1.28 MB) are the clearest avoidable cluster**: `image`'s
   reader API is generic over `R: Read`, so every consumer generates its own
   copy for its reader type. Our own cre_book / cre_engine_api contribute
   about 130-150 KiB of copies each; moving "size only" probes into one
   non-generic helper (like cre_paint using `load_from_memory`) can remove 1-2
   copies.
4. **The font stack** (read-fonts/skrifa/parley/fontique) is about 468 KiB
   across crates; read-fonts is instantiated in 8 crates, but each copy is
   small.
5. **Our own crates contribute only 140 KiB**; the generic surface is small,
   and no internal API needs redesign.
6. Link-time ICF could merge same-shape copies, with an upper bound of about
   4 MB on host; but the device toolchain uses GNU ld (bfd), which has no
   `--icf`, and ThinLTO only merges part of it. The project previously decided
   not to do size optimization (`project_cre_rust_size_pass_reverted`), so this
   is recorded as a fact only.

## Reproduction

```bash
cd ~/src/cre-rust
cargo build --release -p cre-lua           # generates target/release/libcre_lua.so
cargo metadata --format-version 1 > /tmp/meta.json
python3 mono_v2.py target/release/libcre_lua.so /tmp/meta.json      # by crate
python3 mono_shapes.py target/release/libcre_lua.so /tmp/meta.json  # by shape
python3 mono_top.py target/release/libcre_lua.so /tmp/meta.json image_webp zune_jpeg core
```

(The three scripts are temporary tools used for this audit. Their logic parses
v0 mangling: the first crate reference is the defining crate and the last is
the instantiating crate; stripping the trailing instantiating reference gives
the "shape".)

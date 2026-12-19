# cre-rust

**A Rust replacement for KOReader's `cre` module.**

cre-rust implements the API of KOReader's `cre` module (`libkoreader-cre.so`)
on top of the [Blitz](https://github.com/DioxusLabs/blitz) HTML/CSS engine.
KOReader keeps its Lua API and its reader UI; drop the module into
`koreader/libs/` and EPUB, FB2, MOBI, AZW3, HTML, TXT and Markdown open as
before. The layout model, pagination, painter and MathML translator are new
Rust code, guided by crengine's page model, XPointer format and rendering
behaviour. The engine is kept behind a neutral port layer by design: Blitz is
the current adapter, and the layout, pagination, reading and rendering code is
written so another layout engine can replace it without changes.

## Status

Tested with the current KOReader release on:

- a Kindle Paperwhite 2 (ARMv7, soft-float ABI, glibc 2.12);
- the QEMU harness in this repository;
- an x86_64 desktop KOReader build.

The module exports **127 document methods** and **25 module functions**.
Four benchmark tests are ignored and run through `scripts/engine_baseline.sh`.
Device builds are presets of one koxtoolchain script: `kindle`, `kindlepw2`,
`kindlehf`, `kobo` and `kobov5`.

## Design

A book is opened by a format crate, converted into HTML chunks, and laid out
one Blitz document at a time:

```text
book file -> format crate -> HTML chunks -> Blitz document (one chunk)
          -> line and content boxes -> pages -> paint commands -> page bitmap
```

Chunks are sized from the memory the device can spare, so the resident DOM is
one chunk, not the whole book. If the whole book fits, it stays one document,
like crengine: page breaks, page numbers and TOC targets are then exact.

| Crate | Job |
|---|---|
| `cre-resource` | The two resource traits: owned bytes and borrowed slices |
| `cre-book` | Format-independent layer: resource table, chunking, budgets, HTML/CSS/image/font helpers |
| `cre-epub`, `cre-fb2`, `cre-text`, `cre-markdown` | Containers that produce HTML and metadata |
| `cre-pdb`, `cre-mobi`, `cre-kf8` | PalmDB container, MOBI 6 and KF8/AZW3 readers |
| `cre-engine-api` | Neutral engine ports and values; no engine dependencies |
| `cre-engine-blitz` | The Blitz adapter; the only crate that depends on `blitz-*` and `parley` |
| `cre-lib` | Layout, pagination, page lookup, positions, search, images, fonts |
| `cre-paint` | Scene rasterizer, page bitmaps, font gamma |
| `cre-lua` | LuaJIT binding (`libkoreader-cre.so`) |
| `cre-render` | Command-line renderer for tests and debugging |

The upper layers see four ports: `LayoutEngine` (`create`, `settle`, `scroll`,
`paint`), `DomRead`/`DomNode`, `InlineRead` and `TextQuery`. `cre-lib` selects
an adapter through a Cargo feature, and CI fails if `cre-lib` or
`cre-engine-api` starts depending on Blitz. Adding an engine means implementing
those ports; see [`docs/ENGINE_ADAPTER_GUIDE.md`](docs/ENGINE_ADAPTER_GUIDE.md).

## Features

### Formats

| Format | Notes |
|---|---|
| EPUB 2 and EPUB 3 (`.epub`, `.epub3`) | OPF, spine, TOC, page map, CSS, images, fonts, SVG |
| FB2 (`.fb2`, `.fb2.zip`) | Base64 binaries, inline images |
| TXT and HTML (`.txt`, `.log`, `.htm`, `.html`, `.xhtml`, `.xml`) | Plain text, standalone HTML with local resources |
| Zip-wrapped text/HTML (`.txt.zip`, `.log.zip`, `.md.zip`, `.htm.zip`, `.html.zip`, `.htmlz`) | Main entry read from the zip; HTML pictures/CSS served lazily from the archive |
| TCR (`.tcr`) | Psion dictionary-compressed text, decoded to plain text |
| Markdown (`.md`, `.md.zip`) | GFM tables, footnotes, task lists, alerts, raw HTML, heading TOC |
| SVG (`.svg`) | Standalone SVG laid out as a one-page inline SVG |
| MOBI 6 (`.mobi`, `.prc`, `.azw`, `.pdb`) | PalmDOC decompression, EXTH, `filepos` links, images |
| KF8 / AZW3 (`.azw3`) | Separate crate, shared PalmDB container; fixed pages, embedded fonts, series |

The registered extension list mirrors KOReader's `CreDocument:register()`
(longest suffix wins, so `.fb2.zip` and `.rtf.zip` are recognised). Palm
Database files and TCR streams are identified by their header as well.

Formats KOReader registers that are not implemented yet are recognised and
return a clear error instead of being misread: FB3, DOC/DOCX/DOCM, ODT, RTF
(including `.rtf.zip`) and CHM.

### MathML

Blitz has no MathML support. The adapter translates a presentation subset into
plain HTML boxes that the normal layout engine understands: tokens, `mrow`,
`mfenced`, scripts, `mfrac`, `msqrt`/`mroot`, `mtable`, `mspace`, `mpadded`,
`mstyle`, `merror`, `mphantom`, `menclose`, `mmultiscripts` and `maction`.

The parts that took the most work:

- radical signs are **drawn**, not scaled glyphs: the vinculum starts exactly
  where the surd's tip ends, and the surd is two thin strokes, so the sign
  keeps its stroke weight at any height and works with any font;
- stretched fences read the **glyph's ink height from the font's MATH table**
  and grow their box to the content height;
- `movablelimits` and `displaystyle` are honoured, `mstyle` works per formula,
  and scripts climb to the top or foot of a tall base;
- empty script slots are ignored, `maction` renders only the selected child,
  and `mathcolor`, `mathbackground`, `mathsize` and `mathvariant` become CSS on
  the generated boxes;
- `mtable` draws `frame`, `rowlines` and `columnlines` and applies
  `rowalign`/`columnalign`;
- OpenType MATH constants (script scale, shifts, rule thickness, axis height)
  come from the selected math font, including KOReader's `font-family: math`.

### Pagination, navigation and selection

- Pages are built from line boxes and content boxes, not by slicing a tall
  canvas: forced breaks, margins, page flows and page maps.
- Images and display formulas stay whole; an item that does not fit moves to
  the next page instead of being cut. An inline formula grows its line, so the
  line moves as a unit.
- XPointer V2 strings round-trip in both directions, with page ↔ XPointer and
  a simplified CFI.
- Word and sentence lookup at a screen position, including CJK.
- Highlight and selection rectangles per line segment, measured from the
  line's actual glyph ink, with the source block and byte offset tracked
  through the chunked layout.
- Full-text search returns per-page rectangles.
- Scroll view is a viewport stitched from page bitmaps, with viewport
  coordinates exposed to Lua.

### Painting

Rendering is a scene rasterizer on `tiny-skia`, with an optional `vello_cpu`
backend:

- glyph runs with arbitrary affine transforms: stretched fences, synthetic
  oblique, skew and rotated text are resampled per glyph;
- layers with opacity, blend modes, `filter: blur()`, `filter: drop-shadow()`
  and color-matrix filters, plus backdrop filters;
- `box-shadow` (outset and inset), border radius, gradients, image brushes and
  clip layers;
- grayscale and color page bitmaps with a font-contrast gamma curve for e-ink;
- bounded caches for decoded resources and page images.

### Fonts

- TTF, OTF, TTC and OTC files, with face selection inside a collection (Noto
  Serif CJK JP/KR/SC/TC/HK and similar).
- Fonts embedded in the book (`@font-face`, TTF/OTF/WOFF/WOFF2) through the
  same resource provider, with the declared family, weight and style.
- The reader's **Embedded Fonts** toggle and the book's font list: the engine
  reports the families a book declares and can drop them at layout time,
  without reopening the book.
- Generic family lists, fallback chains, font bias, bold and italic synthesis,
  and the reader's `font-family: math` slot.
- CJK metrics and vertical punctuation data from the font.

### Memory

The Blitz DOM costs about **128 bytes per byte of HTML**, so memory scales with
one chunk, not with the book.

- The generated HTML of every chunk is kept for the session as **one LZ4 block
  per chunk** and decompressed only when that chunk is laid out. Real prose
  compresses to about 55%.
- The EPUB generator streams chunks: it decodes one spine document at a time
  and hands each finished chunk to the compressor. On a 24 MB text book at a
  38 MB budget this cut the open peak from 132 MB to 64 MB, with the same chunk
  split and page count.
- MOBI, AZW3/KF8 and FB2 get the same treatment: the PalmDB is memory-mapped so
  only the records the parser reads are faulted in, images are indexed by
  record range instead of copied, and the generator hands out one chunk at a
  time. A 43 MB AZW3 opened at a 38 MB budget peaked at 34 MB instead of 61 MB.
- Blitz decodes every image of a chunk while it parses it. A raster `<img>` is
  therefore served to Blitz as a transparent SVG carrying the real intrinsic
  size, and `cre-paint` paints the real pixels at the drawn size; JPEGs are
  decoded with DCT scaling. A 15-photo book went from 105 MB to 33 MB of engine
  RSS at open.
- A book that cannot fit is refused with a page that explains the shortfall.
  The estimate is computed from the XHTML size in the EPUB zip before the book
  is read, so a refusal appears in milliseconds.

## Limits

- **No disk cache, by design.** We deliberately do not keep a rendered copy on
  disk. Every open re-reads the container, converts the markup and re-chunks
  the book, so reopening the same book is not faster; that is the cost we
  accept to avoid a cache format and its invalidation rules. An optional cache
  is future work, not a hidden dependency.
- Vertical writing (`writing-mode: vertical-rl`) is not supported. Blitz lays
  out horizontal text only.
- BiDi is not supported yet: `direction` and `unicode-bidi` are not honoured
  end-to-end. This waits on upstream Blitz.
- Text hyphenation is not applied. The module stores the dictionary name only.
- MathML is a presentation subset. An `mtable` is kept on one page rather than
  split between rows; huge formulas are clipped, as an inline table would be in
  crengine.
- MOBI and KF8: no DRM, and CSS support is whatever the flow carries.
- EPUB CFI output is simplified.
- Two-page view and some page-flow APIs are partial. Scroll view is a
  page-bitmap viewport, so the page top margin remains visible at each page
  seam; fixed-layout pages step whole pages.
- Some `cre.cpp` APIs still return fixed values; see [`TODO.md`](TODO.md).
- Page breaks can differ from crengine when a book has to be split into chunks;
  chunk boundaries always start a page.
- At very low free memory this engine cannot match crengine with a small
  `cre_storage_size_factor`, because Blitz cannot serialize or restore a DOM.

## Build and test

Requirements: Linux or WSL, Rust 1.99.1 (pinned by `rust-toolchain.toml`),
`git` and `bash`. Tests use the fonts bundled in `fixtures/fonts/` and the
books in `fixtures/koreader-test-data/`; no system fonts are needed. Device
builds need the KOReader
[koxtoolchain](https://github.com/koreader/koxtoolchain).

Desktop module:

```sh
bash scripts/build-cre-lua-luajit-module.sh
```

The script writes `target/release/libkoreader-cre.so`. Copy it to
`koreader/libs/` and keep a backup of the original.

Device builds use one script with presets:

```sh
./scripts/build-cre-lua-luajit-module-koxtoolchain.sh --help
./scripts/build-cre-lua-luajit-module-koxtoolchain.sh kindlepw2
```

The presets pin the compiler prefix, Rust target, float ABI and CPU flags of
the matching KOReader target, and fail if the module needs a glibc symbol newer
than the family's bound. The Paperwhite 2 script is a thin wrapper around the
`kindlepw2` preset. The module is about 20 MB; see
[`docs/KINDLE.md`](docs/KINDLE.md) for the glibc 2.12 and softfp details.

Tests:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Render pages with the command-line tool:

```sh
cargo run -p cre-render -- --toc fixtures/koreader-test-data/leaves.epub /tmp/pages 3 758 1024
```

Run the real Kindle KOReader under `qemu-user`:

```sh
tools/qemu-kindle/run.sh /path/to/book.epub
```

The first run downloads KOReader to `~/.cache/cre-qemu-kindle`. Use
`--headless` for no window; the log is at
`~/.cache/cre-qemu-kindle/reader.log`. `QK_SCRIPT` loads a Lua file after a book
is ready, for page turns, TOC jumps and timing. See
[`tools/qemu-kindle/README.md`](tools/qemu-kindle/README.md).

Drive the real x86 KOReader emulator with a temporary probe plugin (long-press
through `ReaderHighlight:onHold`, image/word hit tests, page screenshots,
footer page-count convergence, embedded-font toggle and TOC jumps):

```sh
tools/koreader-emulator-probe/run-probe.sh ~/books/juliet.epub hold 1,2,3,4
HEADLESS=1 tools/koreader-emulator-probe/run-probe.sh ~/books/juliet.epub pages 1,2,3
```

Set `KOREADER_DIR` if the checkout is not `$HOME/koreader`; `BUILD=0` skips
rebuilding the x86 library. See
[`tools/koreader-emulator-probe/README.md`](tools/koreader-emulator-probe/README.md)
for modes, environment variables and output.

### Diagnostic environment variables

| Variable | Effect |
|---|---|
| `CRE_AVAILABLE_MB=N` | Pretend the device has N MB free |
| `CRE_IGNORE_LOW_MEMORY=1` | Open a book the device would refuse |
| `CRE_FORCE_LOW_MEMORY=1` | Show the low-memory diagnostic page |
| `CRE_LAZY_OPEN=1` / `0` | Force lazy or full layout at open |
| `CRE_LAYOUT_PROFILE=1` | Time the open pass: chunks, LZ4, trimming, workers |
| `CRE_LAYOUT_WORKERS=N` | Force the number of parallel chunk layouts |
| `CRE_RENDER_PROFILE=1` | Split page render time into record / raster / convert |
| `CRE_PAINT_BACKEND=tiny\|vello` | Painter backend in a build with `vello-cpu` |
| `CRE_RESOURCE_CACHE_KB=N` | EPUB resource cache size in KB (default 4096) |
| `CRE_LUA_TRACE_PATH=FILE` | Write a trace of the Lua API calls |

## Documentation

- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md): the pipeline, the engine seam
  and the design decisions.
- [`docs/CRATES.md`](docs/CRATES.md): crate layering, resource traits and how a
  new format fits in.
- [`docs/ENGINE_ADAPTER_GUIDE.md`](docs/ENGINE_ADAPTER_GUIDE.md): how to add or
  replace a layout engine.
- [`docs/ENGINE_PORT_PROGRESS.md`](docs/ENGINE_PORT_PROGRESS.md) and
  [`docs/ENGINE_BASELINE.md`](docs/ENGINE_BASELINE.md): the port phases, gates
  and baseline measurements.
- [`docs/MEMORY.md`](docs/MEMORY.md): the memory model and why books are
  chunked.
- [`docs/IMAGES.md`](docs/IMAGES.md): size placeholders, DCT scaling and
  page-fit plates.
- [`docs/FONTS.md`](docs/FONTS.md): embedded fonts, collections and the math
  font.
- [`docs/KINDLE.md`](docs/KINDLE.md): glibc 2.12, softfp and the build audit.
- [`docs/PAGE-NUMBERS.md`](docs/PAGE-NUMBERS.md): the background-layout plugin
  and how the reader learns the final page numbers.
- [`docs/REVIEW.md`](docs/REVIEW.md): review findings and the remaining work.
- [`TODO.md`](TODO.md): `cre.cpp` API parity.

## Project rules

- Keep the Lua API compatible with KOReader.
- Use Blitz, Parley, Stylo and the other existing libraries before writing new
  code.
- Do not add a cache or an optimisation that hides a layout bug.
- Add a regression test for each fixed bug.

## License

AGPL-3.0-or-later. See [`LICENSE`](LICENSE). KOReader uses the same license.

## Credits

- [KOReader](https://github.com/koreader/koreader) and crengine.
- [Blitz](https://github.com/DioxusLabs/blitz),
  [Stylo](https://github.com/servo/stylo),
  [Taffy](https://github.com/DioxusLabs/taffy) and
  [Parley](https://github.com/linebender/parley).
- [koxtoolchain](https://github.com/koreader/koxtoolchain).
- The font, image and SVG crates in `Cargo.toml`.

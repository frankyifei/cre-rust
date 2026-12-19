# Engine-port Phase 0 baseline

Phase 0 of `cre-rust_Rendering_Engine_Replaceability_Implementation_Plan_(English).md`.
Every later phase is compared against these numbers (gates G5 and G6). The
generating command is `scripts/engine_baseline.sh`; the raw report is reproduced
below.

- Date: 2026-12-07
- Commit: `76346bf` on top of the plan baseline `0abacc8`; Phase 0 adds tests,
  scripts and documentation only, so the product code is still the baseline.
- Machine: AMD Ryzen 7 5800X (8 cores / 16 threads), 48 GB RAM, WSL2
  (Linux 6.18.54.1-microsoft-standard), no CPU pinning.
- Toolchain: `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1`.
- Benchmark book: `fixtures/koreader-test-data/leaves.epub` (1 384 027 bytes,
  911 pages, 13 chunks), `DejaVuSerif.ttf` as the reader face.
- 7 runs per item; the table reports the median, minimum and maximum. Only
  compare numbers measured on the same machine and toolchain.

Performance is not compared across machines. The absolute numbers below are
meaningful only as a ratio: a phase commit that moves `open+layout` by more than
+1 %, `render_page` by more than +1 % or `hit_test` / `word_at` p50 by more than
+2 % fails G5.

## Effective release profile (D4)

The plan asks for the real settings, not just what `Cargo.toml` shows. They are:

- `Cargo.toml`: `[profile.release] panic = "unwind"` only; `opt-level` stays at
  the default `3`, `codegen-units` at the default `16` for host builds.
- Device builds (`scripts/build-cre-lua-luajit-module-koxtoolchain.sh`, preset
  `kindlepw2`): `CARGO_PROFILE_RELEASE_LTO=thin`,
  `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1`, and per-preset
  `RUSTFLAGS="-C target-cpu=cortex-a9 -C target-feature=+vfp3,+neon,-soft-float,+strict-align"`
  (the other presets use their own target-cpu/target-feature pair from the same
  table).
- CI: `dtolnay/rust-toolchain` pinned to `1.99.1`; the host module is built by
  `scripts/build-cre-lua-luajit-module.sh` with no profile overrides.
- No `CARGO_PROFILE_RELEASE_*` or `RUSTFLAGS` came from the environment when the
  baseline ran.

D4 freezes these: no phase may change `lto`, `codegen-units`, `opt-level` or
`RUSTFLAGS`.

## Open + layout

| item | median | min | max | n |
| --- | --- | --- | --- | --- |
| open + layout ms | 247.741 | 246.100 | 272.763 | 7 |
| layout pass ms | 221.5 | 219.6 | 245.8 | 7 |
| line collection ms, per chunk (`lines=`) | 5.4 | 1.0 | 10.6 | 91 |
| peak RSS kB | 83 252 | 81 196 | 84 416 | 7 |

`open+layout` is the wall time inside `bench::bench_open` around
`Document::with_options_exact` plus `ensure_layout_complete`. `layout pass` and
`lines` come from `CRE_LAYOUT_PROFILE=1` (the per-chunk stage timer in
`document/mod.rs` / `geometry.rs`); `lines` is the line-collection stage the
plan names as hot path (1). Peak RSS is `/usr/bin/time -v` around the test
process itself, not cargo.

### Resident bytes

The accounted bytes are identical across all seven runs (the script verifies
this). G5 compares these fields exactly; the process RSS printed separately is
diagnostic and moves with the machine.

```text
bench memory source_bytes=1384027 compressed_source_bytes=561760 placeheld_images=0 chunk_count=13 laid_out_chunks=13 page_count=911 page_meta_bytes=29152 line_entries=22560 xpointer_bytes=41436 anchor_entries=1164 glyph_cache_bytes=0 page_bitmap_bytes=0 active_line_boxes=937 active_text_nodes=729 font_bytes=22187324 resource_cache_bytes=1912061 pinned_bytes=93 svg_cache_bytes=0 page_map_source_bytes=9
bench report need=34068080 dom_bytes=8417856 index_bytes=484400 stored_bytes=561760 html_bytes=1384027 largest_chunk=131529 reserve=25165824
```

`memory` is `Document::memory_breakdown()` (`document/query.rs`); `report` is the
open-time `MemoryReport` (`support/memory_report.rs`). `line_entries` is
22 560 × 24 B on 64-bit; the line-table entry size must not change (C4).

## Micro-benchmarks

Each cell is the median over 7 runs of the in-process p50; the per-run p50 is
computed over 305 XPointer samples, 124 `hit_test` / `word_at` samples and 8
page renders.

| benchmark | median of run p50 µs | min | max | n |
| --- | --- | --- | --- | --- |
| `xpointer_from_page` | 0.030 | 0.030 | 0.030 | 7 |
| `page_from_xpointer` | 0.050 | 0.050 | 0.050 | 7 |
| `hit_test` | 4.540 | 4.440 | 4.890 | 7 |
| `word_at` | 10.180 | 10.080 | 10.870 | 7 |
| `render_page` (first render of each page) | 57 042.607 | 50 990.341 | 61 576.357 | 7 |

`render_page` includes paint plus rasterization and the glyph-cache warm-up of
each page's first render; sampling eight spread pages covers the book.

## armv7 release library (G6)

Built with preset `kindlepw2` (soft-float, Cortex-A9 VFP+NEON), LTO thin,
codegen-units 1. Product code is unchanged in Phase 0, so this artifact is the
baseline for `0abacc8`.

- file: `target-arm-kindlepw2-linux-gnueabi/armv7-unknown-linux-gnueabi/release/libkoreader-cre.so`
- bytes: 21 182 340
- SHA-256: `347c5b959bb9f010219dfe502197a8de9bc26fe47c39bb68449e3c46c9507b02`
- exported symbols (`nm -D --defined-only`): 7, list SHA-256
  `317b61cf8cf95715b9e6ab93ff01587189526404c55d0a9d4ea181eea8eff676`

```text
Servo_NumericType_MatchesAngle
Servo_NumericType_MatchesLength
Servo_NumericType_MatchesLengthPercentage
Servo_NumericType_MatchesNumber
Servo_NumericType_MatchesPercentage
getauxval
luaopen_cre
```

G6 allows at most +16 KiB and requires this symbol set to stay unchanged (Lua
ABI).

## Coupling metrics (G7)

`scripts/engine_seam_metrics.sh` at the same commit:

- `NodeId` 89 (xpointer.rs 52, mathml.rs 7, dom.rs 6, lib.rs 5,
  page_boxes.rs 5, text.rs 4, chunk.rs 3, navigate.rs 3, svg.rs 2,
  document/mod.rs 2); the test-only `testing/` harness is outside the ratchet;
- `Node` 75 (xpointer.rs 42, dom.rs 14, page_breaks.rs 6, geometry.rs 4,
  page_boxes.rs 3, navigate.rs 2, svg.rs 2, text.rs 2);
- `HtmlDocument` 36, `BaseDocument` 5, `TextLayout` 2, `ParleySelection` 2,
  `Cluster` 2, `PositionedLayoutItem` 3, `Cursor` 3, `Scene` 2,
  `paint_scene` 4;
- `into_engine` 0 / `from_engine` 0 (Phase 1 introduces them; the call count
  becomes N0);
- D1 font symbols: `support/font_support.rs` 20, `paint/ink.rs` 5, `layout.rs`
  3, `lib.rs` 2, `document/mod.rs` 1; 0 outside the allowlist.

Later phases may only bring these down.

## Golden master (G3, retired)

The Phase 0 golden master was removed on 2026-12-19 once the engine seam
stabilized; `src/testing/golden`, `tests/golden` and `scripts/engine_golden.sh`
are gone. The baseline below is kept for historical reference.

The characterization suite in `crates/cre-lib/src/testing/golden` covered 19 repository
fixtures plus 6 committed test books and 6 private books supplied through
`CRE_GOLDEN_CORPUS` (CJK, vertical text, SVG spine, MOBI, KF8, large), 157
settings lines in total. Private books store text as digests only and are never
copied into the repository.

- verify with private corpus: 42 s, byte-for-byte identical;
- verify with the repository corpus only (missing books skipped): 14 s;
- determinism self-check: three full generations, identical (130 s).

Run with `scripts/engine_golden.sh`; `UPDATE_GOLDEN=1` regenerates and refuses
to run when `CI` is set.

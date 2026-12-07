# Engine-port progress

Reference: `cre-rust_Rendering_Engine_Replaceability_Implementation_Plan_(English).md`.
One entry per plan step. Gate results are recorded with their measured values.

## Phase 0 — safety net (done)

| commit | what |
| --- | --- |
| `1e2307f` | the plan itself |
| `99b5fca` | `scripts/engine_seam_metrics.sh` + starting numbers |
| `76346bf` | golden master harness, goldens, MathML fixture, `scripts/engine_golden.sh` |
| `808bd18` | micro-benchmarks, `scripts/engine_baseline.sh`, `docs/ENGINE_BASELINE.md` |
| `b1bda55` | test-only harness moved under `src/testing` (deslop wide-directory) |

Gates at the end of Phase 0: fmt/clippy clean; 329 tests; golden identical with
and without the private corpus and stable over three generations; armv7 check;
deslop `ok`; baselines recorded in `docs/ENGINE_BASELINE.md` (open+layout
247.7 ms, render p50 57.0 ms, hit_test 4.54 us, word_at 10.18 us, RSS 83.3 MB,
.so 21 182 340 B / 7 symbols).

## Phase 1 — engine-neutral `NodeKey` (done)

| commit | what |
| --- | --- |
| `eea3af3` | `NodeKey` + line boxes (N0 conversions recorded) |
| `68a8a87` | `ActiveChunk` image / rendered-text sets |
| `e3878a8` | `LayoutTextMap` / `TextMapCache` keys |
| `8a5061f` | TOC anchors |
| `fe32111` | line-table `BlockId` |
| `b4b3fd4` | neutral `Tag` enum; `NodeKey`/`Tag` moved into `engine/` |
| `2245f5f` | C4 line-entry size assertion |
| `ffc19f3` | baseline-script filter fix after the module move |

Phase 1 gates: golden identical, 330 tests, armv7 .so size delta 0 with an
unchanged symbol set, NodeId 89 → 62, N0 = 22 `into_engine` / 20 `from_engine`.

## Phase 2 — read-only DOM port (`DomRead`) (done)

| commit | what |
| --- | --- |
| `75ecbd8` | port module (`engine/dom_port.rs`) + `dom.rs` |
| `7bfb00c` | `paint/page_boxes.rs` |
| `f41f92e` | `pagination/page_breaks.rs` |
| `7c1d8d1` | `reading/navigate.rs` |
| `2b582ad` | `reading/xpointer.rs` (last; document/mod.rs was covered across the steps) |

The port: `DomRead` (GAT node handle, `root()`, `node(key)`, `client_rect`,
`client_rects`, `parse_selector`) and `DomNode` (key, parent, lazy children,
element/text/anonymous predicates, tag and tag name, attribute by `AttrName`,
text, inline text, text layout, padded box bounds, layout-order children,
selector match, outer HTML), implemented for `HtmlDocument` and a `Copy`
`BlitzNode` wrapper. Static dispatch only; no `dyn`, no new allocations.

Exit criterion: no engine `Node` / `element_data` / `text_data` usage remains in
`dom.rs`, `page_boxes.rs`, `page_breaks.rs`, `document/mod.rs`, `navigate.rs`
or `xpointer.rs`; the only `\bNode\b` matches left are the port's own `D::Node`
associated type.

### Phase 2 gates

- G1: fmt and `clippy --workspace --all-targets -D warnings` clean.
- G2: 330 passed, 0 failed, 6 ignored.
- G3: golden master byte-for-byte identical at every step and at the phase end.
- G4: armv7 `cargo check` clean; `deslop-please` `ok`.
- G5 (phase end): open+layout 229.8 ms (baseline 247.7), line collection
  5.0 ms/chunk (5.4), peak RSS 83.3 MB, accounted bytes exactly equal. An
  interleaved same-window A/B against the Phase 1 commit measured render_page
  48.4 vs 49.2 ms (current vs baseline), hit_test 4.37 vs 4.65 µs and word_at
  ~9.1 vs ~10.6 µs — no regression; the earlier +6 % render reading was load.
- G6 (phase end): rebuilt `libkoreader-cre.so` is 21 178 244 B (delta −4 KiB)
  with the same exported symbol list (identical SHA-256).
- G7 (ratchet): `NodeId` 62 → 11, `Node` 53 → 14, `HtmlDocument` 25 → 15,
  `into_engine` 13, `from_engine` 9. D1 font allowlist unchanged.

## Phase 3 — read-only inline-layout port (`InlineRead`) (next)

Purpose: move `inline_layout_data`, `TextLayout`, glyph runs, `inline_box.id`
and `source_nodes()` behind the adapter. Remaining engine touch: the port's
`text_layout()` (parley `TextLayout`) exposed to `xpointer.rs` only; Phase 3
replaces it with neutral line/text-pieces accessors and removes the last
`TextLayout` names outside `engine/`. Read first: `geometry.rs` line
collection, `LayoutTextMap::new` / `TextMapCache`, `paint/ink.rs`,
`dom.rs::line_text_from_root`. Performance red line: the line-collection
micro-benchmark must not regress; iterators stay lazy with no intermediate
`Vec`.

## Blocked / open

Nothing is waiting on a human. The D1 scope assumption (Phase 4 proceeds with
the Blitz `TextQuery` implementation inside the engine module) is accepted; the
D1 font leak and the D2 crate split stay deferred as the plan decided.

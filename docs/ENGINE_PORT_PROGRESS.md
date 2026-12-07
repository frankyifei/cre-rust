# Engine-port progress

Reference: `cre-rust_Rendering_Engine_Replaceability_Implementation_Plan_(English).md`.
One entry per plan step. Gate results are recorded with their measured values.

## Phase 0 — safety net (done)

Commits (in order, on top of `0abacc8`):

| commit | what |
| --- | --- |
| `1e2307f` | the plan itself |
| `99b5fca` | `scripts/engine_seam_metrics.sh` + starting numbers |
| `76346bf` | golden master harness, goldens, MathML fixture, `scripts/engine_golden.sh` |
| `808bd18` | micro-benchmarks, `scripts/engine_baseline.sh`, `docs/ENGINE_BASELINE.md` |
| `b1bda55` | test-only harness moved under `src/testing` (deslop wide-directory) |

Gate results at the end of Phase 0:

- G1: `cargo fmt --check` clean; `cargo clippy --workspace --all-targets -D warnings` clean.
- G2: `cargo test --workspace` — 329 passed, 0 failed, 6 ignored
  (the 6 ignored are the golden master, its determinism run and 4 benchmarks).
  Baseline was 327; the count only grew.
- G3: `scripts/engine_golden.sh` verifies byte-for-byte with the private corpus
  (50 s) and with the repository corpus only (missing books skipped, 14 s).
  `scripts/engine_golden.sh determinism` generated the whole corpus three times
  with identical output (130 s).
- G4: `cargo check --workspace --target armv7-unknown-linux-gnueabihf` clean;
  `deslop-please --allow .deslop-please.allow` reports `ok`.
- G5 / G6 / G7: recorded in `docs/ENGINE_BASELINE.md` (open+layout 247.7 ms,
  render_page p50 57.0 ms, hit_test p50 4.54 us, word_at p50 10.18 us, peak RSS
  83.3 MB, accounted bytes identical over 7 runs; `.so` 21 182 340 B, 7 exported
  symbols; seam metrics `NodeId` 89 / `Node` 75 / `into_engine` 0).

Notes on the harness (details in `ENGINE_PORT_NOTES.md`):

- The golden master lives in `crates/cre-lib/src/testing/golden` because the
  blitz-only line-table digest needs crate-private access; it is `#[cfg(test)]`
  and compiled out of the product.
- Goldens are generated and verified in release (`cargo test --release`); the
  large books are ~20x slower in debug and the two profiles are never mixed.
- The private corpus and fonts stay outside the repository; see
  `ENGINE_PORT_NOTES.md` for the environment variables.

## Phase 1 — engine-neutral `NodeKey` (next)

Planned steps, one commit each, driven by the compiler:

1. `src/model/ids.rs`: `#[repr(transparent)] NodeKey(u64)` with the same size,
   alignment and ordering as `NodeId`; conversions (`from_engine` / `into_engine`)
   only inside `engine/`; compile-time size/align assertion.
2. Migrate, in order: `LineBox.node_id / source_element_id`; `ActiveChunk`
   `image_nodes / rendered_text_nodes`; `TextMapCache / LayoutTextMap` keys;
   `document/mod.rs` line indices and anchor maps; the page table.
3. Grep `Point`, `QualName` / `LocalName` / `local_name!` and `.name.local`
   comparisons; introduce the neutral `Tag` enum the plan describes.
4. Confirm `NodeId` is never written to disk or exposed to Lua.
5. Record the `into_engine` call count as N0 (the Phase 2 work list).

Phase 0 already established the starting coupling numbers and `into_engine = 0`.

## Blocked / open

Nothing is waiting on a human. The D1 scope assumption (Phase 4 proceeds with
the Blitz `TextQuery` implementation inside the engine module) is accepted; the
D1 font leak and the D2 crate split stay deferred as the plan decided.

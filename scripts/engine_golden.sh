#!/usr/bin/env bash
# Runs the engine-port golden master (Phase 0 characterization suite).
#
# Usage:
#   scripts/engine_golden.sh                   # verify (gate G3)
#   UPDATE_GOLDEN=1 scripts/engine_golden.sh   # regenerate; never in CI
#   scripts/engine_golden.sh determinism       # three-run stability self-check
#
# The private corpus and the fonts are not in the repository. Point
# CRE_GOLDEN_CORPUS at a directory holding the books listed in
# crates/cre-lib/src/testing/golden/corpus.rs; missing books are skipped, so the
# committed public part still runs everywhere. Font selection defaults to
# DejaVu Serif plus any installed CJK fallback and can be pinned with
# CRE_GOLDEN_FONT / CRE_GOLDEN_FALLBACK_FONTS.
#
# Tests are single-threaded on purpose: CRE_AVAILABLE_MB is process-wide.
# Goldens are generated and verified in release; a debug run is ~20x slower on
# the large books, and the two profiles must not be mixed.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

case "${1:-verify}" in
    verify) filter=golden_master ;;
    determinism) filter=golden_determinism ;;
    *)
        echo "usage: $0 [verify|determinism]" >&2
        exit 2
        ;;
esac

cargo test --release -p cre-lib --lib "$filter" -- --ignored --test-threads=1 --nocapture

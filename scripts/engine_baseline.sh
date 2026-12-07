#!/usr/bin/env bash
# Phase 0 performance, memory and size baseline for the engine-port plan.
#
# Every number is measured on this machine and compared with itself in later
# phases (plan gates G5/G6). Run the sections separately if a single run takes
# too long:
#
#   scripts/engine_baseline.sh open    # open + layout, peak RSS, memory report
#   scripts/engine_baseline.sh micro   # xpointer / hit_test / word_at / render
#   scripts/engine_baseline.sh size    # armv7 release .so size and symbols
#   scripts/engine_baseline.sh all     # everything (default)
#
# Each item runs CRE_BASELINE_RUNS times (default 7) and reports median/min/max.
# Overrides: CRE_BENCH_BOOK (default fixtures/koreader-test-data/leaves.epub),
# CRE_GOLDEN_FONT / CRE_GOLDEN_FALLBACK_FONTS (must match the golden master),
# CRE_ARMV7_SO (default the kindlepw2 target directory).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

section="${1:-all}"
runs="${CRE_BASELINE_RUNS:-7}"
font="${CRE_GOLDEN_FONT:-/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf}"
export CRE_GOLDEN_FONT="$font"
so="${CRE_ARMV7_SO:-target-arm-kindlepw2-linux-gnueabi/armv7-unknown-linux-gnueabi/release/libkoreader-cre.so}"

if [ -z "${CRE_BENCH_BOOK:-}" ]; then
    book="fixtures/koreader-test-data/leaves.epub"
    if [ -f "$book" ]; then
        CRE_BENCH_BOOK="$(cd "$(dirname "$book")" && pwd)/$(basename "$book")"
    fi
fi
export CRE_BENCH_BOOK

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

test_binary=""

# Builds the lib test binary once and records its path. The benchmarks are then
# run directly (not through cargo), so /usr/bin/time -v measures the test
# process instead of cargo waiting for it.
build_test_binary() {
    [ -n "$test_binary" ] && return
    test_binary=$(cargo test --release -p cre-lib --lib --no-run --message-format=json 2>/dev/null |
        python3 -c 'import json, sys
for line in sys.stdin:
    try:
        message = json.loads(line)
    except ValueError:
        continue
    if message.get("reason") == "compiler-artifact" and message.get("executable") and message.get("profile", {}).get("test"):
        print(message["executable"])
        break')
    if [ -z "$test_binary" ]; then
        echo "error: could not locate the cre-lib test binary" >&2
        exit 1
    fi
}

stats() {
    sort -g | awk '{ values[NR] = $1 }
        END {
            if (NR == 0) { print "n=0"; exit }
            printf "median=%s min=%s max=%s n=%d", values[int((NR + 1) / 2)], values[1], values[NR], NR
        }'
}

run_test() {
    build_test_binary
    "$test_binary" "$1" --ignored --exact --test-threads=1 --nocapture
}

report_environment() {
    echo "# Baseline environment"
    echo
    echo "- date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "- commit: $(git rev-parse --short HEAD) ($(git describe --always --dirty))"
    echo "- rustc: $(rustc -V)"
    echo "- cargo: $(cargo -V)"
    echo "- toolchain file: $(tr '\n' ' ' < rust-toolchain.toml)"
    echo "- cpu: $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2- | sed 's/^ *//')"
    echo "- kernel: $(uname -srm)"
    echo "- book: ${CRE_BENCH_BOOK:-<missing>}"
    echo "- fonts: $font"
    echo "- runs per item: $runs"
    echo
    echo "## Effective release profile (D4)"
    echo
    echo "- Cargo.toml: $(grep -A2 '^\[profile.release\]' Cargo.toml | tr '\n' ' ')"
    echo "- device build script defaults:"
    grep -n 'CARGO_PROFILE_RELEASE_LTO\|CARGO_PROFILE_RELEASE_CODEGEN_UNITS' \
        scripts/build-cre-lua-luajit-module-koxtoolchain.sh | sed 's/^/  /'
    echo "- CI toolchain: $(grep -m1 -A1 'toolchain:' .github/workflows/ci.yml | tail -1 | sed 's/^ *//')"
    echo "- environment overrides: $(env | grep -E '^(CARGO_PROFILE_RELEASE_|RUSTFLAGS=)' | tr '\n' ' ' || true)"
    echo
}

report_open() {
    build_test_binary
    local run out err open_ms rss_kb
    local -a opens rsses layout lines
    for run in $(seq 1 "$runs"); do
        out="$work/open.$run.out"
        err="$work/open.$run.err"
        /usr/bin/time -v env CRE_LAYOUT_PROFILE=1 \
            "$test_binary" testing::bench::bench_open \
            --ignored --exact --test-threads=1 --nocapture >"$out" 2>"$err" \
            || { cat "$err"; exit 1; }
        open_ms=$(grep -o 'bench open_ms=[0-9.]*' "$out" | head -1 | cut -d= -f2)
        rss_kb=$(grep 'Maximum resident set size' "$err" | awk -F': ' '{print $2}' | tr -d ' ')
        opens+=("$open_ms")
        rsses+=("$rss_kb")
        while IFS= read -r value; do
            [ -n "$value" ] && layout+=("$value")
        done < <(grep -o 'profile layout pass: [0-9.]*ms' "$err" | grep -o '[0-9.]*' || true)
        while IFS= read -r value; do
            [ -n "$value" ] && lines+=("$value")
        done < <(grep -o 'lines=[0-9.]*' "$err" | cut -d= -f2 || true)
    done

    echo "## Open + layout (release)"
    echo
    echo "| item | median | min | max | n |"
    echo "| --- | --- | --- | --- | --- |"
    echo "| open+layout ms | $(printf '%s\n' "${opens[@]}" | stats | sed 's/median=\([^ ]*\) min=\([^ ]*\) max=\([^ ]*\) n=\([^ ]*\)/\1 | \2 | \3 | \4/') |"
    echo "| layout pass ms | $(printf '%s\n' "${layout[@]}" | stats | sed 's/median=\([^ ]*\) min=\([^ ]*\) max=\([^ ]*\) n=\([^ ]*\)/\1 | \2 | \3 | \4/') |"
    echo "| line collection ms (per chunk) | $(printf '%s\n' "${lines[@]}" | stats | sed 's/median=\([^ ]*\) min=\([^ ]*\) max=\([^ ]*\) n=\([^ ]*\)/\1 | \2 | \3 | \4/') |"
    echo "| peak RSS kB | $(printf '%s\n' "${rsses[@]}" | stats | sed 's/median=\([^ ]*\) min=\([^ ]*\) max=\([^ ]*\) n=\([^ ]*\)/\1 | \2 | \3 | \4/') |"
    echo
    echo "### Resident bytes (query.rs breakdown and open-time MemoryReport)"
    echo
    echo "G5 compares the accounted fields exactly; the process RSS inside"
    echo "\`resident\` is diagnostic and varies with the machine."
    echo
    echo '```'
    grep '^bench memory\|^bench report' "$work/open.1.out"
    echo '```'
    echo
    local distinct
    distinct=$(for file in "$work"/open.*.out; do
        grep -h '^bench memory\|^bench report' "$file" | sha256sum | cut -d' ' -f1
    done | sort -u | wc -l)
    if [ "$distinct" -ne 1 ]; then
        echo "WARNING: memory figures differ between runs ($distinct distinct digests)"
        echo
    fi
}

report_micro() {
    local test run name metric value
    for test in bench_xpointer bench_interaction bench_render; do
        for run in $(seq 1 "$runs"); do
            run_test "testing::bench::$test" >"$work/$test.$run.out" 2>"$work/$test.$run.err" \
                || { cat "$work/$test.$run.err"; exit 1; }
        done
    done

    echo "## Micro-benchmarks (release, in-process p50 per run)"
    echo
    echo "| benchmark | median of run p50 us | min | max | n |"
    echo "| --- | --- | --- | --- | --- |"
    for test in bench_xpointer bench_interaction bench_render; do
        while IFS= read -r name; do
            [ -z "$name" ] && continue
            value=$(awk -v wanted="$name" '
                /^bench / {
                    name = $2
                    for (i = 3; i <= NF; i++) {
                        split($i, pair, "=")
                        if (name == wanted && pair[1] == "p50_us") print pair[2]
                    }
                }' "$work"/$test.*.out | stats \
                | sed 's/median=\([^ ]*\) min=\([^ ]*\) max=\([^ ]*\) n=\([^ ]*\)/\1 | \2 | \3 | \4/')
            echo "| $name | $value |"
        done < <(grep -h '^bench ' "$work"/$test.*.out | awk '{print $2}' | sort -u)
    done
    echo
}

report_size() {
    echo "## armv7 release size and ABI symbols"
    echo
    if [ ! -f "$so" ]; then
        echo "missing: $so (build with scripts/build-cre-lua-luajit-module-koxtoolchain.sh kindlepw2)"
        return
    fi
    echo "- file: $so"
    echo "- bytes: $(stat -c%s "$so")"
    echo "- sha256: $(sha256sum "$so" | cut -d' ' -f1)"
    nm -D --defined-only "$so" | awk '{print $3}' | sort >"$work/symbols.txt"
    echo "- exported symbols (nm -D --defined-only): $(wc -l <"$work/symbols.txt")"
    echo "- symbol-list sha256: $(sha256sum "$work/symbols.txt" | cut -d' ' -f1)"
    echo
    echo '```'
    cat "$work/symbols.txt"
    echo '```'
    echo
}

case "$section" in
    open)
        report_environment
        report_open
        ;;
    micro)
        report_micro
        ;;
    size)
        report_environment
        report_size
        ;;
    all)
        report_environment
        report_open
        report_micro
        report_size
        ;;
    *)
        echo "usage: $0 [open|micro|size|all]" >&2
        exit 2
        ;;
esac

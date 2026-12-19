#!/usr/bin/env bash
# Drive the real x86 KOReader emulator and print what the reader did.
#
# Usage:
#   tools/koreader-emulator-probe/run-probe.sh BOOK [MODE] [PAGES]
#
# Examples:
#   tools/koreader-emulator-probe/run-probe.sh ~/books/juliet.epub hold 1,2,3,4
#   HEADLESS=1 tools/koreader-emulator-probe/run-probe.sh ~/books/zyj.epub pages 1,2,3
#   tools/koreader-emulator-probe/run-probe.sh ~/books/juliet.epub fonts 1
#
# MODE: hold   simulate ReaderHighlight:onHold (images first, then text)
#       image  call getWordFromPosition / getImageFromPosition directly
#       pages  same as image, one screenshot per page
#       footer sample page counts, footer cache and pending rerenderings
#       fonts  toggle embedded fonts through ReaderTypeset and sample RSS
#       toc    print TOC entries and follow KOReader's own jump path
# PAGES: comma-separated 1-based page numbers, or "all".
#
# Environment:
#   KOREADER_DIR=$HOME/koreader          KOReader source/emulator checkout
#   KOREADER_SIMULATE=legacy-paperwhite  device profile ("" disables --simulate)
#   BUILD=0                              skip rebuilding/deploying the x86 lib
#   HEADLESS=1                           SDL dummy video/audio (no WSLg window)
#   CRE_PROBE_X=100 CRE_PROBE_Y=300      page point in screen pixels
#   CRE_PROBE_STEP=1.5                   seconds to wait after GotoPage
#   CRE_PROBE_OUT=/tmp/cre_probe.txt
#   CRE_PROBE_SHOT_DIR=/tmp
#   CRE_PROBE_TIMEOUT=240                seconds before killing the emulator
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
KOREADER_DIR="${KOREADER_DIR:-$HOME/koreader}"
BOOK="${1:-}"
MODE="${2:-hold}"
PAGES="${3:-1,2,3}"
BUILD="${BUILD:-1}"
HEADLESS="${HEADLESS:-0}"
CRE_PROBE_X="${CRE_PROBE_X:-100}"
CRE_PROBE_Y="${CRE_PROBE_Y:-300}"
CRE_PROBE_STEP="${CRE_PROBE_STEP:-1.5}"
CRE_PROBE_OUT="${CRE_PROBE_OUT:-/tmp/cre_probe.txt}"
CRE_PROBE_SHOT_DIR="${CRE_PROBE_SHOT_DIR:-/tmp}"
CRE_PROBE_TIMEOUT="${CRE_PROBE_TIMEOUT:-240}"
CRE_PROBE_LOG="${CRE_PROBE_LOG:-$CRE_PROBE_SHOT_DIR/cre_probe_reader.log}"
CRE_PROBE_VERBOSE="${CRE_PROBE_VERBOSE:-0}"
KOREADER_SIMULATE="${KOREADER_SIMULATE:-legacy-paperwhite}"

# Device profile passed to the emulator. kodev --simulate sets these same
# environment variables; the headless path launches reader.lua directly, so
# set them here too.
case "$KOREADER_SIMULATE" in
    legacy-paperwhite)
        SIM_ENV=(EMULATE_READER_W=758 EMULATE_READER_H=1024 EMULATE_READER_DPI=212) ;;
    kindle)
        SIM_ENV=(EMULATE_READER_W=600 EMULATE_READER_H=800 EMULATE_READER_DPI=167) ;;
    kobo-forma)
        SIM_ENV=(EMULATE_READER_W=1440 EMULATE_READER_H=1920 EMULATE_READER_DPI=300) ;;
    kobo-aura-one)
        SIM_ENV=(EMULATE_READER_W=1404 EMULATE_READER_H=1872 EMULATE_READER_DPI=300) ;;
    kobo-clara|kindle-paperwhite)
        SIM_ENV=(EMULATE_READER_W=1072 EMULATE_READER_H=1448 EMULATE_READER_DPI=300) ;;
    kobo-h2o)
        SIM_ENV=(EMULATE_READER_W=1080 EMULATE_READER_H=1429 EMULATE_READER_DPI=265) ;;
    hidpi)
        SIM_ENV=(EMULATE_READER_W=1500 EMULATE_READER_H=2000 EMULATE_READER_DPI=600) ;;
    "")
        SIM_ENV=() ;;
    *)
        echo "error: unknown KOREADER_SIMULATE profile: $KOREADER_SIMULATE" >&2
        exit 2 ;;
esac

if [ -z "$BOOK" ]; then
    echo "usage: $0 BOOK [hold|image|pages|footer|fonts|toc] [PAGES]" >&2
    exit 2
fi
if [ ! -f "$BOOK" ]; then
    echo "error: book not found: $BOOK" >&2
    exit 2
fi
if [ ! -d "$KOREADER_DIR" ]; then
    echo "error: KOReader checkout not found: $KOREADER_DIR" >&2
    exit 2
fi

PLUGIN_DEST="$KOREADER_DIR/plugins/creprobe.koplugin"
cleanup() {
    rm -rf "$PLUGIN_DEST"
}
trap cleanup EXIT INT TERM

if [ "$BUILD" = "1" ]; then
    echo "== building x86 cre-lua"
    (cd "$ROOT" && bash scripts/build-cre-lua-luajit-module.sh)
    for dest in \
        "$KOREADER_DIR/base/build/x86_64-linux-gnu-debug/libs/libkoreader-cre.so" \
        "$KOREADER_DIR/koreader-emulator-x86_64-linux-gnu-debug/koreader/libs/libkoreader-cre.so"
    do
        if [ -e "$dest" ]; then
            cp "$ROOT/target/release/libkoreader-cre.so" "$dest"
        fi
    done
fi

rm -rf "$PLUGIN_DEST"
cp -r "$ROOT/tools/koreader-emulator-probe/probe.koplugin" "$PLUGIN_DEST"
mkdir -p "$CRE_PROBE_SHOT_DIR"
rm -f "$CRE_PROBE_OUT" "$CRE_PROBE_SHOT_DIR"/cre_probe_page*.png

export CRE_PROBE_MODE="$MODE"
export CRE_PROBE_PAGES="$PAGES"
export CRE_PROBE_X
export CRE_PROBE_Y
export CRE_PROBE_STEP
export CRE_PROBE_OUT
export CRE_PROBE_SHOT_DIR
: > "$CRE_PROBE_LOG"

run_status=0
if [ "$HEADLESS" = "1" ]; then
    echo "== running headless (SDL dummy, simulate ${KOREADER_SIMULATE:-none})"
    (cd "$KOREADER_DIR/koreader-emulator-x86_64-linux-gnu-debug/koreader" && \
        env "${SIM_ENV[@]}" SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy \
        timeout "$CRE_PROBE_TIMEOUT" ./reader.lua -d "$BOOK") \
        >>"$CRE_PROBE_LOG" 2>&1 || run_status=$?
else
    echo "== running emulator with WSLg (simulate ${KOREADER_SIMULATE:-none})"
    (cd "$KOREADER_DIR" && timeout "$CRE_PROBE_TIMEOUT" ./kodev run \
        ${KOREADER_SIMULATE:+--simulate "$KOREADER_SIMULATE"} "$BOOK") \
        >>"$CRE_PROBE_LOG" 2>&1 || run_status=$?
fi

if [ "$CRE_PROBE_VERBOSE" = "1" ] || [ "$run_status" != "0" ]; then
    echo "== reader log ($CRE_PROBE_LOG)"
    tail -40 "$CRE_PROBE_LOG" || true
fi

echo "== probe output ($CRE_PROBE_OUT)"
if [ -f "$CRE_PROBE_OUT" ]; then
    cat "$CRE_PROBE_OUT"
else
    echo "(missing; the reader may have failed before onReaderReady)"
fi

echo "== screenshots ($CRE_PROBE_SHOT_DIR/cre_probe_page*.png)"
ls -l "$CRE_PROBE_SHOT_DIR"/cre_probe_page*.png 2>/dev/null || echo "(none)"

exit "$run_status"

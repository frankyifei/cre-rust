#!/usr/bin/env bash
# Engine-seam coupling metrics for cre-lib.
#
# Counts, per source file, how often engine types and parley text types are
# named in modules outside `src/engine/`. The seam plan
# (docs/cre-rust_Rendering_Engine_Replaceability_Implementation_Plan_(English).md)
# uses these numbers as a ratchet: later phases may only bring them down. The D1
# allowlist records the files that may keep font-related symbols until the font
# work is picked up.
#
# Output is stable (sorted by path) so a saved run can be diffed against a new
# one. `into_engine` is the Phase 1 work list and is zero before the port lands.
#
# Usage: scripts/engine_seam_metrics.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

src=crates/cre-lib/src

# Engine symbols tracked by the plan. `Node` is matched word-bounded so
# `NodeId` and `NodeKey` are not counted as `Node`.
symbols=(
    NodeId BaseDocument HtmlDocument TextLayout Node ParleySelection
    Cluster PositionedLayoutItem Cursor Scene paint_scene
)

# D1: font handling is deferred, so these files may keep font symbols. Files
# outside this list may not gain any. Verified in Phase 0 by grepping every
# fontique type below.
d1_allowlist=(
    lib.rs
    layout.rs
    document/mod.rs
    paint/ink.rs
    support/font_support.rs
)
font_symbols=(
    FontContext Collection CollectionOptions SourceCache FamilyId GenericFamily
    Blob FontData
)

count_symbol() {
    local file=$1 symbol=$2
    { grep -oE "\\b${symbol}\\b" "$file" 2>/dev/null || true; } | wc -l | tr -d ' '
}

# `testing/` is the test-only harness (golden master and benchmarks); it is
# not product coupling, so it is not part of the ratchet.
files=$(find "$src" -name '*.rs' -not -path "$src/engine/*" -not -path "$src/testing/*" | sort)

printf 'engine seam metrics: %s\n' "$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
printf 'file'
for symbol in "${symbols[@]}"; do printf '\t%s' "$symbol"; done
printf '\n'

declare -a totals
for index in "${!symbols[@]}"; do totals[index]=0; done

while IFS= read -r file; do
    relative=${file#"$src/"}
    printf '%s' "$relative"
    for index in "${!symbols[@]}"; do
        value=$(count_symbol "$file" "${symbols[index]}")
        totals[index]=$((totals[index] + value))
        printf '\t%s' "$value"
    done
    printf '\n'
done <<< "$files"

printf 'TOTAL'
for value in "${totals[@]}"; do printf '\t%s' "$value"; done
printf '\n\n'

into_engine=$({ grep -rhoE '\binto_engine\(' "$src" --include='*.rs' || true; } | wc -l | tr -d ' ')
from_engine=$({ grep -rhoE '\bfrom_engine\(' "$src" --include='*.rs' || true; } | wc -l | tr -d ' ')
printf 'into_engine calls: %s\nfrom_engine calls: %s\n\n' "$into_engine" "$from_engine"

printf 'D1 font allowlist (font symbols per allowed file)\n'
declare -A allowed
for prefix in "${d1_allowlist[@]}"; do allowed["$prefix"]=1; done
for prefix in "${d1_allowlist[@]}"; do
    file="$src/$prefix"
    [ -f "$file" ] || continue
    sum=0
    for symbol in "${font_symbols[@]}"; do
        sum=$((sum + $(count_symbol "$file" "$symbol")))
    done
    printf '%s\t%s\n' "$prefix" "$sum"
done

violations=0
while IFS= read -r file; do
    relative=${file#"$src/"}
    [ -n "${allowed[$relative]:-}" ] && continue
    for symbol in "${font_symbols[@]}"; do
        count=$(count_symbol "$file" "$symbol")
        if [ "$count" -gt 0 ]; then
            printf 'D1 violation: %s names %s %s times\n' "$relative" "$symbol" "$count"
            violations=$((violations + 1))
        fi
    done
done <<< "$files"

printf 'D1 violations outside the allowlist: %s\n' "$violations"

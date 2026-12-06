#!/usr/bin/env bash
# Builds the cre-lua crate as the LuaJIT loadable module for KOReader's
# e-ink device families with the KOReader koxtoolchain cross toolchains
# (the NiLuJe crosstool-NG builds KOReader itself compiles against).
#
# The presets mirror koreader-base's Makefile.defs: the CHOST compiler
# prefix, the float ABI used by TARGET_CFLAGS, and the GLIBC_VERSION_MAX
# bound of each TARGET. As with the official KOReader builds, the module
# is linked against the toolchain's sysroot (so ELF symbol version
# bindings resolve against the device's glibc, not the build host's) and
# keeps the Lua C API symbols undefined for the host LuaJIT to provide at
# dlopen time. Soft-float presets additionally enable the `old-glibc`
# feature when the device glibc predates getauxval (2.16).
#
# Run with --help for the preset list and the environment overrides.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

usage() {
    cat <<'EOF'
Usage: build-cre-lua-luajit-module-koxtoolchain.sh <preset>

Builds libkoreader-cre.so for one KOReader e-ink device family.

Presets (CHOST compiler prefix / Rust target / glibc bound):
  kindle      Kindle 4, Touch, Paperwhite 1
              arm-kindle5-linux-gnueabi / armv7-unknown-linux-gnueabi / 2.12
              (softfp, Cortex-A8 VFP+NEON)
  kindlepw2   Kindle Paperwhite 2
              arm-kindlepw2-linux-gnueabi / armv7-unknown-linux-gnueabi / 2.12
              (softfp, Cortex-A9 VFP+NEON)
  kindlehf    Kindle FW 5.16.3+ (Paperwhite 4 and later)
              arm-kindlehf-linux-gnueabihf / armv7-unknown-linux-gnueabihf / 2.20
              (hardfp, Cortex-A9 VFP+NEON)
  kobo        Kobo armv7 devices
              arm-kobo-linux-gnueabihf / armv7-unknown-linux-gnueabihf / 2.15
              (hardfp, Cortex-A8 VFP+NEON)
  kobov5      Kobo FW 5.x era (A53-generation SoCs)
              arm-kobov5-linux-gnueabihf / armv7-unknown-linux-gnueabihf / 2.35
              (hardfp, armv7-A baseline + NEON)

Every preset needs the koxtoolchain for its CHOST installed, and the
matching Rust target added to the pinned toolchain in rust-toolchain.toml
(see rustup target list --installed).

Environment overrides:
  X_TOOLS           koxtoolchain install prefix
                    (default: ~/x-tools/<CHOST>)
  TOOL_PREFIX       compiler prefix inside X_TOOLS/bin
                    (default: the preset's CHOST)
  CARGO_TARGET_DIR  cargo target directory
                    (default: target-<CHOST>, so presets do not clobber
                    each other or the host build in target/)
  CRE_NO_VFP=1      soft-float presets only: build the all-software-float
                    fallback instead of the VFP+NEON variant.

Each build is audited: it fails if the linked module requires a newer
glibc symbol version than the preset allows, if luaopen_cre is not
exported, or if a non-libc, non-Lua symbol is left undefined (a warning).
The output is written to
  <CARGO_TARGET_DIR>/<Rust target>/release/libkoreader-cre.so
and belongs on the device as koreader/libs/libkoreader-cre.so.

Examples:
  ./scripts/build-cre-lua-luajit-module-koxtoolchain.sh kobo
  ./scripts/build-cre-lua-luajit-module-koxtoolchain.sh kindlehf
  X_TOOLS=$HOME/x-tools/arm-kobo-linux-gnueabihf \
    ./scripts/build-cre-lua-luajit-module-koxtoolchain.sh kobo
  ./scripts/build-cre-lua-luajit-module-arm-kindlepw2.sh   # kindlepw2 wrapper
EOF
}

if [ "$#" -eq 0 ]; then
    usage >&2
    exit 1
fi
case "$1" in
    -h | --help | help)
        usage
        exit 0
        ;;
esac

preset_kindle() {
    PRESET_DESC="Kindle 4 / Touch / Paperwhite 1"
    RUST_TARGET=armv7-unknown-linux-gnueabi
    DEFAULT_TOOL_PREFIX=arm-kindle5-linux-gnueabi
    FLOAT_ABI=soft
    CPU_FLAGS=(-C target-cpu=cortex-a8 -C target-feature=+vfp3,+neon,-soft-float,+strict-align)
    OLD_GLIBC=1
    MAX_GLIBC=2.12
}

preset_kindlepw2() {
    PRESET_DESC="Kindle Paperwhite 2"
    RUST_TARGET=armv7-unknown-linux-gnueabi
    DEFAULT_TOOL_PREFIX=arm-kindlepw2-linux-gnueabi
    FLOAT_ABI=soft
    CPU_FLAGS=(-C target-cpu=cortex-a9 -C target-feature=+vfp3,+neon,-soft-float,+strict-align)
    OLD_GLIBC=1
    MAX_GLIBC=2.12
}

preset_kindlehf() {
    PRESET_DESC="Kindle FW 5.16.3+ (Paperwhite 4 and later)"
    RUST_TARGET=armv7-unknown-linux-gnueabihf
    DEFAULT_TOOL_PREFIX=arm-kindlehf-linux-gnueabihf
    FLOAT_ABI=hard
    CPU_FLAGS=(-C target-cpu=cortex-a9 -C target-feature=+vfp3,+neon,+strict-align)
    OLD_GLIBC=0
    MAX_GLIBC=2.20
}

preset_kobo() {
    PRESET_DESC="Kobo armv7"
    RUST_TARGET=armv7-unknown-linux-gnueabihf
    DEFAULT_TOOL_PREFIX=arm-kobo-linux-gnueabihf
    FLOAT_ABI=hard
    CPU_FLAGS=(-C target-cpu=cortex-a8 -C target-feature=+vfp3,+neon,+strict-align)
    OLD_GLIBC=1
    MAX_GLIBC=2.15
}

preset_kobov5() {
    PRESET_DESC="Kobo FW 5.x (A53-generation SoCs)"
    RUST_TARGET=armv7-unknown-linux-gnueabihf
    DEFAULT_TOOL_PREFIX=arm-kobov5-linux-gnueabihf
    FLOAT_ABI=hard
    # KOReader compiles this target as -march=armv7-a -mtune=cortex-a53
    # -mfpu=neon. Rust has no tune-only knob, so pin the armv7-A baseline
    # with NEON instead of the A53 instruction set: every device the target
    # covers is 32-bit software on A53-class or older ARMv7 CPUs.
    CPU_FLAGS=(-C target-feature=+vfp3,+neon,+strict-align)
    OLD_GLIBC=0
    MAX_GLIBC=2.35
}

case "$1" in
    kindle) preset_kindle ;;
    kindlepw2) preset_kindlepw2 ;;
    kindlehf) preset_kindlehf ;;
    kobo) preset_kobo ;;
    kobov5) preset_kobov5 ;;
    *)
        echo "error: unknown preset: $1 (see --help)" >&2
        exit 1
        ;;
esac

if [ "${CRE_NO_VFP:-0}" = "1" ] && [ "$FLOAT_ABI" = "hard" ]; then
    echo "error: CRE_NO_VFP applies only to soft-float presets, not $1" >&2
    exit 1
fi

TOOL_PREFIX="${TOOL_PREFIX:-$DEFAULT_TOOL_PREFIX}"
X_TOOLS="${X_TOOLS:-$HOME/x-tools/$TOOL_PREFIX}"
TOOL="${X_TOOLS}/bin/${TOOL_PREFIX}"

gcc="${TOOL}-gcc"
ar="${TOOL}-ar"
nm="${TOOL}-nm"
strip="${TOOL}-strip"
readelf="${TOOL}-readelf"
objdump="${TOOL}-objdump"

for tool in "$gcc" "$ar" "$nm" "$strip" "$readelf" "$objdump"; do
    if [ ! -x "$tool" ]; then
        echo "error: missing toolchain binary: $tool" >&2
        echo "set X_TOOLS to the koxtoolchain install prefix for $1" >&2
        exit 1
    fi
done

target_env="${RUST_TARGET//-/_}"
target_env="${target_env^^}"
lower_target="${RUST_TARGET//-/_}"

export "CARGO_TARGET_${target_env}_LINKER=${gcc}"
export "CARGO_TARGET_${target_env}_AR=${ar}"
export "CARGO_TARGET_${target_env}_NM=${nm}"
export "CC_${lower_target}=${gcc}"
export "CXX_${lower_target}=${TOOL}-g++"
export "AR_${lower_target}=${ar}"
export CROSS_COMPILE="${TOOL_PREFIX}-"
export LINUX=1
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target-${TOOL_PREFIX}}"

# The default variant enables VFP3+NEON while keeping the preset's float
# ABI. On the soft-float ABI (+soft-float is the Rust default for
# armv7-unknown-linux-gnueabi), +strict-align is not optional: VFP loads
# fault on unaligned addresses and the softfp ABI only guarantees 8-byte
# alignment at public interfaces. CRE_NO_VFP=1 builds the safe
# all-software-float fallback instead.
echo "== preset $1: $PRESET_DESC"
if [ "${CRE_NO_VFP:-0}" = "1" ]; then
    echo "== building software-float variant (CRE_NO_VFP=1)"
    EXTRA_RUSTFLAGS=()
else
    echo "== building VFP+NEON variant"
    EXTRA_RUSTFLAGS=("${CPU_FLAGS[@]}")
fi
if [ "${#EXTRA_RUSTFLAGS[@]}" -gt 0 ]; then
    extra=""
    for flag in "${EXTRA_RUSTFLAGS[@]}"; do
        extra+=" $flag"
    done
    export RUSTFLAGS="${RUSTFLAGS:-}${extra}"
fi

# LTO + one codegen unit: the module is ~21 MB without it, which costs RSS
# (executed pages) and flash space; thin LTO typically removes a third.
export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-thin}"
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-1}"

cargo_args=()
if [ "$OLD_GLIBC" = "1" ]; then
    cargo_args+=(--features old-glibc)
fi
cargo build --release --target "$RUST_TARGET" -p cre-lua "${cargo_args[@]}"

release_dir="${CARGO_TARGET_DIR}/${RUST_TARGET}/release"
out="${release_dir}/libkoreader-cre.so"
cp "${release_dir}/libcre_lua.so" "$out"
"$strip" --strip-unneeded "$out"

echo
echo "== built: $out =="
ls -la "$out"
file "$out" 2>/dev/null || true

max_glibc="$("$objdump" -T "$out" | grep -oE 'GLIBC_[0-9]+\.[0-9]+' | sort -V -u | tail -1)"
max_glibc="${max_glibc#GLIBC_}"
echo "max required glibc symbol version: ${max_glibc:-none} (preset limit: ${MAX_GLIBC})"
if [ -n "$max_glibc" ] && [ -n "$MAX_GLIBC" ]; then
    highest="$(printf '%s\n%s\n' "$MAX_GLIBC" "$max_glibc" | sort -V | tail -n 1)"
    if [ "$highest" != "$MAX_GLIBC" ]; then
        echo "error: module requires glibc $max_glibc, newer than the $1 limit $MAX_GLIBC" >&2
        exit 1
    fi
fi

needed="$("$readelf" -d "$out" | grep NEEDED | sed -E 's/.*\[(.*)\]/\1/' | tr '\n' ' ')"
echo "NEEDED: $needed"

# Weak symbols ("w") are optional: Rust falls back when the old libc lacks
# them. Only hard undefineds outside libc/GCC versions are suspicious.
bad_undefined="$("$nm" -D --undefined-only "$out" \
    | grep -vE ' lua' \
    | grep -vE '^ +w ' \
    | grep -vE 'GLIBC_|GCC_' \
    || true)"
if [ -n "$bad_undefined" ]; then
    echo "WARNING: unexpected non-libc undefined symbols:" >&2
    echo "$bad_undefined" >&2
fi

if ! "$nm" -D --defined-only "$out" | grep -q ' T luaopen_cre$'; then
    echo "error: luaopen_cre is not exported" >&2
    exit 1
fi
lua_undefined="$("$nm" -D --undefined-only "$out" | grep -cE ' lua' || true)"
echo "exported entry point: luaopen_cre"
echo "undefined Lua API symbols (resolved by host LuaJIT): $lua_undefined"
echo
echo "deploy: copy to the device as koreader/libs/libkoreader-cre.so"

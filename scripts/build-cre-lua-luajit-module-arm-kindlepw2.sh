#!/usr/bin/env bash
# Historical entry point for the Kindle Paperwhite 2 module. It is now a
# thin wrapper around the general koxtoolchain build script, which carries
# the target parameters and the audits; existing invocations keep working
# unchanged.
#
#   ./scripts/build-cre-lua-luajit-module-arm-kindlepw2.sh
#
# Environment overrides (X_TOOLS, TOOL_PREFIX, CARGO_TARGET_DIR,
# CRE_NO_VFP) and the other device presets are documented in
#   ./scripts/build-cre-lua-luajit-module-koxtoolchain.sh --help
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [ "$#" -gt 0 ]; then
    # Forward flags such as --help; the kindlepw2 preset applies to a bare
    # call only.
    exec "${here}/build-cre-lua-luajit-module-koxtoolchain.sh" "$@"
fi
exec "${here}/build-cre-lua-luajit-module-koxtoolchain.sh" kindlepw2

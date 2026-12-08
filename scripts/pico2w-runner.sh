#!/usr/bin/env bash
# Cargo runner for Pico 2 W cookbook crates: uses probe-rs when a debug probe
# is attached; otherwise builds <bin>.uf2 and flashes via picotool if in BOOTSEL.
set -euo pipefail

if [ "$#" -lt 1 ]; then
    echo "usage: $0 <elf-binary>" >&2
    exit 2
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=pico2w-common.sh
source "$SCRIPT_DIR/pico2w-common.sh"

ELF="$1"
UF2="${ELF}.uf2"

if pico2w_has_debug_probe; then
    exec probe-rs run --chip RP2350 "$ELF"
fi

if ! command -v picotool >/dev/null 2>&1; then
    echo "error: no RP2350 debug probe attached and 'picotool' is not installed." >&2
    echo "Attach a debug probe for probe-rs, or install picotool to build/flash .uf2." >&2
    exit 1
fi

echo "No debug probe attached; building UF2..."
pico2w_convert_uf2 "$ELF" "$UF2"
echo "UF2 ready: $UF2"

if picotool info >/dev/null 2>&1; then
    echo "RP2350 in BOOTSEL mode detected; flashing $UF2..."
    exec picotool load -u -v -x "$UF2" -t uf2
else
    echo "No RP2350 in BOOTSEL mode detected; skipping flash."
    echo "Hold BOOTSEL while plugging in to flash automatically, or copy $UF2 to the RP2350 drive."
fi

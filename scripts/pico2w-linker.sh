#!/usr/bin/env bash
# Linker wrapper for Pico 2 W cookbook crates: links with rust-lld and, when no
# debug probe is attached, emits a sibling <bin>.uf2 image via picotool.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=pico2w-common.sh
source "$SCRIPT_DIR/pico2w-common.sh"

rust-lld "$@"

# Only post-process primary binary executables.
if [ -z "${CARGO_BIN_NAME:-}" ]; then
    exit 0
fi

extract_output_elf() {
    local prev=""
    local arg
    for arg in "$@"; do
        if [ "$prev" = "-o" ]; then
            printf '%s\n' "$arg"
            return 0
        fi
        case "$arg" in
            -o?*)
                printf '%s\n' "${arg#-o}"
                return 0
                ;;
            @*)
                local resp="${arg#@}"
                if [ -f "$resp" ]; then
                    local rprev="" line
                    while IFS= read -r line; do
                        line="${line#\"}"
                        line="${line%\"}"
                        if [ "$rprev" = "-o" ]; then
                            printf '%s\n' "$line"
                            return 0
                        fi
                        case "$line" in
                            "-o "*)
                                line="${line#-o }"
                                line="${line#\"}"
                                line="${line%\"}"
                                printf '%s\n' "$line"
                                return 0
                                ;;
                            -o?*)
                                printf '%s\n' "${line#-o}"
                                return 0
                                ;;
                        esac
                        rprev="$line"
                    done < "$resp"
                fi
                ;;
        esac
        prev="$arg"
    done
    return 1
}

resolve_profile_dir() {
    local out_elf="$1"
    local d1 d2 d3 d4 d5
    d1="$(dirname "$out_elf")"
    d2="$(dirname "$d1")"
    if [ "$(basename "$d1")" = "deps" ]; then
        printf '%s\n' "$d2"
        return 0
    fi
    d3="$(dirname "$d2")"
    d4="$(dirname "$d3")"
    d5="$(dirname "$d4")"
    if [ "$(basename "$d1")" = "out" ] && [ "$(basename "$d4")" = "build" ]; then
        printf '%s\n' "$d5"
        return 0
    fi
    return 1
}

out_elf="$(extract_output_elf "$@" || true)"
if [ -z "$out_elf" ] || [ ! -f "$out_elf" ]; then
    exit 0
fi

profile_dir="$(resolve_profile_dir "$out_elf" || true)"
if [ -z "$profile_dir" ] || [ ! -d "$profile_dir" ]; then
    exit 0
fi

if ! pico2w_has_debug_probe && command -v picotool >/dev/null 2>&1; then
    uf2_out="${profile_dir}/${CARGO_BIN_NAME}.uf2"
    pico2w_convert_uf2 "$out_elf" "$uf2_out" >/dev/null
fi

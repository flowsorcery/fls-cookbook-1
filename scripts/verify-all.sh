#!/usr/bin/env bash
# Verify all cookbook crates pass formatting, host tests, and target checks
# (boards capability matrix + actors + handwritten + w61 + nucleo_u545 + pico2w; optional esp32s3).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PASS=0
FAIL=0

for d in "$ROOT"/boards "$ROOT"/crates/w61 "$ROOT"/chapters/*/{actors,handwritten,nucleo_u545,pico2w,esp32s3}; do
  [ -f "$d/Cargo.toml" ] || continue
  name="${d#"$ROOT/"}"
  if (cd "$d" && cargo fmt --check); then
    echo "PASS (fmt): $name"
    PASS=$((PASS + 1))
  else
    echo "FAIL (fmt): $name"
    FAIL=$((FAIL + 1))
  fi
done

for d in "$ROOT"/chapters/*/actors "$ROOT"/chapters/*/handwritten "$ROOT"/crates/w61; do
  [ -f "$d/Cargo.toml" ] || continue
  name="${d#"$ROOT/"}"
  if (cd "$d" && cargo test --quiet); then
    echo "PASS (test): $name"
    PASS=$((PASS + 1))
  else
    echo "FAIL (test): $name"
    FAIL=$((FAIL + 1))
  fi
done

for feat in \
  pico2w pico2w,wifi pico2w,sensors pico2w-usb pico2w,power pico2w-wifi pico2w,wdt pico2w,multicore pico2w-ota pico2w-trace pico2w-full \
  nucleo_u545 nucleo_u545,sensors nucleo-usb nucleo_u545,power nucleo-wifi nucleo-usb,nucleo-wifi nucleo_u545,wdt nucleo_u545,multicore nucleo-ota nucleo-ota,nucleo-wifi nucleo-trace nucleo-full nucleo-full,nucleo-wifi; do
  if (cd "$ROOT/boards" && cargo check --quiet --target thumbv8m.main-none-eabihf --features "$feat"); then
    echo "PASS: boards ($feat)"
    PASS=$((PASS + 1))
  else
    echo "FAIL: boards ($feat)"
    FAIL=$((FAIL + 1))
  fi
done

for d in "$ROOT"/chapters/*/{nucleo_u545,pico2w}; do
  [ -f "$d/Cargo.toml" ] || continue
  name="${d#"$ROOT/chapters/"}"
  if (cd "$d" && cargo check --quiet); then
    echo "PASS: $name"
    PASS=$((PASS + 1))
  else
    echo "FAIL: $name"
    FAIL=$((FAIL + 1))
  fi
  if grep -q '^wifi =' "$d/Cargo.toml"; then
    if (cd "$d" && cargo check --quiet --features wifi); then
      echo "PASS (--features wifi): $name"
      PASS=$((PASS + 1))
    else
      echo "FAIL (--features wifi): $name"
      FAIL=$((FAIL + 1))
    fi
  fi
done

if command -v rustup >/dev/null 2>&1 && rustup toolchain list | grep -q "^esp"; then
  if [ -f "$HOME/export-esp.sh" ]; then
    # shellcheck disable=SC1091
    source "$HOME/export-esp.sh"
  fi
  for feat in \
    esp32s3 esp32s3,sensors esp32s3-usb esp32s3,power esp32s3-wifi esp32s3,wdt esp32s3,multicore esp32s3-ota esp32s3-trace esp32s3-full; do
    if (cd "$ROOT/boards" && cargo +esp check --quiet --target xtensa-esp32s3-none-elf -Z build-std=alloc,core --features "$feat" --release); then
      echo "PASS: boards ($feat)"
      PASS=$((PASS + 1))
    else
      echo "FAIL: boards ($feat)"
      FAIL=$((FAIL + 1))
    fi
  done
  for d in "$ROOT"/chapters/*/esp32s3; do
    [ -f "$d/Cargo.toml" ] || continue
    name="${d#"$ROOT/chapters/"}"
    if (cd "$d" && cargo +esp check --quiet); then
      echo "PASS: $name"
      PASS=$((PASS + 1))
    else
      echo "FAIL: $name"
      FAIL=$((FAIL + 1))
    fi
  done
fi

echo "Summary: $PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]

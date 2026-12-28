#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Tests the PengVIn mod on Linux, then builds the package and loads it.
set -euo pipefail
cd "$(dirname "$0")/../.."
sdk=pengvin/vendor
if [[ -n ${PENGVIN_ROOT:-} ]]; then sdk="$PENGVIN_ROOT/crates/pengvin-mod/include"; fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# The offsets in abi.rs, as checks against the header.
sed -n '/^pub mod at {/,/^}/s/.*pub const \([A-Z_]*\): usize = \([0-9]*\);.*/HOST(\L\1\E, \2);/p' src/pengvin/abi.rs > "$tmp/abi_offsets.h"
sed -n 's/^pub const REGS_RCX: usize = \([0-9]*\);/#define REGS_RCX \1/p' src/pengvin/abi.rs >> "$tmp/abi_offsets.h"
[[ $(grep -c '^HOST' "$tmp/abi_offsets.h") -ge 17 ]]
"${CC:-cc}" -std=c11 -Wall -Wextra -fsyntax-only "-I$sdk" "-I$tmp" pengvin/tests/abi.c
echo "PASS layouts match $sdk/pengvin_mod.h"

cargo test --locked
bash pengvin/package.sh
so=pengvin/build/gyro-aim/gyro-aim.so
nm -D --defined-only "$so" | grep -E ' T pengvin_mod_entry$'
# Loading resolves every symbol; a null host must be refused without a crash.
python3 - "$PWD/$so" <<'PY'
import ctypes, os, sys
mod = ctypes.CDLL(sys.argv[1], mode=os.RTLD_NOW | os.RTLD_LOCAL)
mod.pengvin_mod_entry.restype = ctypes.c_bool
mod.pengvin_mod_entry.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
assert mod.pengvin_mod_entry(None, None) is False
print("PASS the built mod loads and refuses a null host")
PY

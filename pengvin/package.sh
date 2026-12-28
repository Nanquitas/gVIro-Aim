#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the PengVIn mod into pengvin/build/gyro-aim, ready to copy into the mods folder.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --locked
version=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -n 1)
out=pengvin/build/gyro-aim
rm -rf "$out"
mkdir -p "$out"
cp "${CARGO_TARGET_DIR:-target}/release/libGyroAim.so" "$out/gyro-aim.so"
sed "s/@VERSION@/$version/" pengvin/mod.toml > "$out/mod.toml"
cp pengvin/README.md pengvin/70-gyro-aim.rules GyroAim.ini.example GyroRemap.ini.example LICENSE "$out/"
echo "Built $out (GyroAim $version)"

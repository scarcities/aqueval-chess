#!/usr/bin/env bash
# Release build guided by a profile of `bench` (same search, a few percent faster): scripts/pgo.sh [target triple].
# Needs `rustup component add llvm-tools`. The binary ends up in target/<triple>/release/.
set -euo pipefail
cd "$(dirname "$0")/.."
triple=${1:-$(rustc -vV | sed -n 's/^host: //p')}
out=${CARGO_TARGET_DIR:-target}
mkdir -p "$out/pgo"
prof=$(cd "$out/pgo" && (pwd -W 2>/dev/null || pwd)) # Windows: a path rustc understands
rm -f "$prof"/*
# --target keeps the flags away from build.rs.
RUSTFLAGS="-Cprofile-generate=$prof" cargo build --release --target "$triple"
"$out/$triple/release/aqueval" bench
"$(rustc --print sysroot | tr '\\' /)"/lib/rustlib/*/bin/llvm-profdata* merge -o "$prof/bench.profdata" "$prof"/*.profraw
RUSTFLAGS="-Cprofile-use=$prof/bench.profdata" cargo build --release --target "$triple"
"$out/$triple/release/aqueval" bench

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
# The published exe must not need Microsoft's runtime DLL (VCRUNTIME140), which a fresh Windows lacks.
flags=; [[ $triple == *-windows-msvc ]] && flags="-Ctarget-feature=+crt-static"
want=$(sed -n 's/^const SIGNATURE: u64 = \([0-9]*\);.*/\1/p' tests/bench_regression.rs)
check() { # the binary that ships must search the same nodes as the tested one
  local got; got=$("$out/$triple/release/aqueval" bench); echo "$got"
  [ "$(sed -n 's/^Nodes searched  : \([0-9]*\).*/\1/p' <<<"$got")" = "$want" ] || { echo "bench signature is not $want" >&2; exit 1; }
}
# --target keeps the flags away from build.rs.
RUSTFLAGS="$flags -Cprofile-generate=$prof" cargo build --release --target "$triple"
check
"$(rustc --print sysroot | tr '\\' /)"/lib/rustlib/*/bin/llvm-profdata* merge -o "$prof/bench.profdata" "$prof"/*.profraw
RUSTFLAGS="$flags -Cprofile-use=$prof/bench.profdata" cargo build --release --target "$triple"
check

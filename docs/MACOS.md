# aqueval chess on macOS (Apple Silicon)

Checks that the engine (NEON kernel instead of AVX2) builds,
passes the tests and searches exactly like on Linux.

## 1. Install Rust

```
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
rustc --version
```

Xcode command line tools are needed for the linker; if `cargo` complains, run
`xcode-select --install`.

## 2. Clone the repository

```
git clone https://github.com/scarcities/aqueval-chess
cd aqueval-chess
```

The net `nets/aqueval-gen4a-8cbde0f4.nnue` is part of the repository and is embedded at build time.

## 3. Run the tests

```
cargo test --release
```

It must end without failures (161 tests on Linux). The first run takes a few minutes
(perft and the 10k-position cross-check).

## 4. Run the bench

```
cargo build --release
./target/release/aqueval bench
```

The line `Nodes searched  : …` must show exactly the bench signature in `tests/bench_regression.rs` (286012 with the gen-4a net). Nodes/second will differ
from the Linux machine; the node count must not.

## If the bench differs

- Check that you are on the commit you expect (`git log -1`) and that CHANGELOG.md names
  `aqueval-gen4a-8cbde0f4.nnue` as the current net.
- Run the tests: if they show the NEON kernel differing from the scalar one, report that.
- Otherwise something platform-dependent reached the search. It should not: the search
  uses no floating point (late move reductions come from a fixed integer table,
  `src/search/lmr.rs`, and the net is integer-only). Report the number and `rustc --version`.

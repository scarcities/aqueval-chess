# aqueval chess

A UCI-compatible chess engine written in Rust (edition 2021). aqueval chess combines legal bitboard move generation, modern game-tree search, and NNUE evaluation. Built for local play, benchmarking, and engine development.

- **Website & Browser Play:** [aqueval.com/chess](https://aqueval.com/chess) (WebAssembly demo, SPRT log, ratings, roadmap) · [Research notes](https://aqueval.com/research/nnue-endgame-drift-sprt) · Live bot [@aqueval-chess](https://lichess.org/@/aqueval-chess)
- **Strength (v1.1.0):** Listed on [CCRL 40/15](https://computerchess.org.uk/ccrl/4040/cgi/engine_details.cgi?print=Details&each_game=0&eng=Aqueval%201.1.0%2064-bit) (3277 ± 22, 466 games) and [Computer Chess Index](https://computer-chess-index.github.io/cci/EngineDetails.html?engine=Aqueval) (E1 VLTC 3147); ~3120 Elo internal estimate vs Stockfish 17 (UCI_Elo 3190, 60+0.6, 1000 games).
- **Platforms:** Linux and Windows (x86-64), macOS (Apple Silicon). AVX2 is detected at run time, Apple Silicon uses NEON; x86-64 CPUs without AVX2 use scalar inference with identical results at about half the speed.

## Download

Prebuilt binaries for Linux, Windows and macOS are on the [releases page](https://github.com/scarcities/aqueval-chess/releases). Add the binary to a UCI chess GUI such as Cute Chess, Arena, En Croissant or BanksiaGUI.

## Layout

```text
src/board/             board state, FEN, make/unmake, Zobrist hashing
src/movegen/           legal move generation and magic bitboard attacks
src/search/            search, evaluation, move ordering, time management
src/nnue/              network loading, accumulators, AVX2/NEON/scalar inference
src/uci/               UCI protocol and engine options
src/perft/             move-generation validation and node counting
src/bench/             reproducible engine benchmarks
src/datagen/           self-play training data generation
nets/                  bundled NNUE network
scripts/nnue/          Python NNUE training tools
harness/               black-box UCI/perft validation harness
tests/                 integration and regression tests
docs/                  platform notes, NNUE details, roadmap
```

## Quickstart

Requirements: a current stable Rust toolchain with Cargo.

```bash
cargo build --release
cargo test --release
./target/release/aqueval
```

`make pgo` builds the few percent faster binaries of the releases: same search, compiled with a profile of `bench` (needs `rustup component add llvm-tools`).

The executable starts in **UCI mode**. In its terminal session, try:

```text
uci
isready
position startpos
go depth 8
quit
```

You can also connect `target/release/aqueval` to a UCI-compatible chess GUI.

## UCI options

| Option | Default | Meaning |
|---|---|---|
| Hash | 16 | Transposition table size in MB (1–1024) |
| Threads | 1 | Search threads, 1 to 256 (Lazy SMP) |
| Move Overhead | 30 | Milliseconds held back per move for GUI and network lag |
| Contempt | 0 | Centipawns a draw costs aqueval (−100 to 100); negative values make it prefer draws, e.g. against stronger opponents |
| EvalFile | `<embedded>` | Path to another `.nnue` network of the same width |

## Commands

```bash
./target/release/aqueval bench            # deterministic search benchmark
./target/release/aqueval perft 6          # perft from the initial position
./target/release/aqueval divide 4         # per-move perft breakdown
./target/release/aqueval perft 4 "<FEN>"  # perft from a custom position
```

The node count printed by `bench` is the bench signature: it is the same on every platform, because the search and evaluation use no floating point.

## Engine

- **Move generation:** bitboards, magic sliding-piece attacks, pins, checks, castling, promotions, and en passant.
- **Search:** principal variation search with iterative deepening, aspiration windows, a transposition table and quiescence search with SEE. Pruning and reductions: null move, reverse futility, razoring, futility, late move and SEE pruning, a small ProbCut from the transposition table, late move reductions, internal iterative reduction. Check and singular extensions with multicut. Move ordering by killers, counter moves, butterfly and continuation history; correction history for the static eval by pawns, pieces and the last two moves. Lazy SMP with more than one thread.
- **Evaluation:** embedded NNUE network, trained on self-play only.
- **UCI:** supports standard engine communication, position setup, search commands, and runtime options.
- **Validation:** Rust regression tests, perft suites, and an independent UCI test harness. Every search and evaluation feature after the first working search was tested by SPRT with fastchess before merging; failed tests are logged too.

## NNUE

The build embeds the network from `nets/`. To build with another network, set `EVALFILE` at build time:

```bash
EVALFILE=/path/to/network.nnue cargo build --release
```

On x86-64 CPUs without AVX2, NNUE uses scalar inference. Set `AQUEVAL_NO_AVX2=1` to force that path when testing.

### Training data

The bundled network (gen-6), a (4x768 → 768)x2 → 1 SCReLU net with four king zones and mirrored inputs, was trained on 1,253 million positions from aqueval chess's own self-play, scored by aqueval chess's own search with its previous nets (gen-2 to gen-5), with aqueval chess's own trainer. That is an extended version of `scripts/nnue/train.py` with two more outputs that exist only during training; the extension is not in this repository yet. The self-play games start from opening positions taken from human Lichess games, followed by random moves. No Stockfish, Leela or other external evaluations, networks or tablebases were used. Details are in [docs/NNUE.md](docs/NNUE.md).

## Testing

```bash
cargo test --release
AQUEVAL_NO_AVX2=1 cargo test --release
cargo clippy --all-targets -- -D warnings
python3 harness/perft.py --engine target/release/aqueval
```

The perft harness uses Python's standard library and tests the compiled engine through UCI. The NNUE training tools in `scripts/nnue/` have separate Python dependencies; see the NNUE documentation.

## Documentation

```text
TASKS.md               open tasks
CHANGELOG.md           changes and benchmark history
docs/NNUE.md           network format, inference, training
docs/MACOS.md          macOS / Apple Silicon notes
docs/ROADMAP.md        development roadmap
harness/README.md      perft harness options and usage
```

## License

aqueval chess, including the network in `nets/`, is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version. See [LICENSE](LICENSE).

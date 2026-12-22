# Browser build

`src/web.rs` wraps the engine for a web worker (aqueval.com/chess). It is compiled for wasm32
only; native builds do not change.

```sh
rustup target add wasm32-unknown-unknown
RUSTFLAGS="-C target-feature=+simd128" \
  cargo rustc --locked --lib --release --target wasm32-unknown-unknown --crate-type cdylib
# -> target/wasm32-unknown-unknown/release/aqueval.wasm
```

Imports (`env`): `now_ms() -> f64` (a monotonic clock in ms) and `on_info(ptr, len)`, called after
each search depth with JSON: `depth`, `score` (UCI, `cp N` or `mate N`, side to move), `nodes`,
`pv` and `leaf`, the FEN at the end of `pv`.

Exports: write a FEN or UCI move to `input_ptr()` (at most 4096 bytes), then call `reset(len)`,
`play(len)` or `think(ms)`; each returns 1 on success. `snapshot()` and `output_len()` give the
state as JSON. `net_ptr()` and `net_len()` give the embedded net file, `static_eval()` its raw
evaluation of the position, `count_nodes(depth)` a perft.

One thread, 16 MB hash. Playing strength in the browser is not rated.

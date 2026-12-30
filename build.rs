//! Copies the net named by `EVALFILE` (default: the current net in `nets/`) into OUT_DIR so
//! the engine can embed it. The hidden width and the number of king zones are read off the net's size and written to
//! `nnue_shape.rs`, so a net of any supported shape builds without code changes.

use std::{env, fs, path::PathBuf};

/// Net embedded by default; CHANGELOG.md records which net each build uses.
const DEFAULT_NET: &str = "nets/aqueval-gen6-9b8bae7f.nnue";

fn main() {
    println!("cargo:rerun-if-env-changed=EVALFILE");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("embedded.nnue");
    let net = env::var("EVALFILE").ok().filter(|p| !p.is_empty());
    let path = net.unwrap_or_else(|| format!("{}/{DEFAULT_NET}", env::var("CARGO_MANIFEST_DIR").unwrap()));
    println!("cargo:rerun-if-changed={path}");
    let len = fs::copy(&path, &out).unwrap_or_else(|e| panic!("EVALFILE {path}: {e}")) as usize;
    let shape = shape_of(len).unwrap_or_else(|| panic!("net of {len} bytes matches no supported shape"));
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("nnue_shape.rs"), format!("{shape:?}")).unwrap();
}

/// (Hidden width h, king zones k) whose net is `len` bytes: i16 words for k·768·h feature weights, h biases, 2·h output
/// weights and one output bias, padded to 64 bytes. h: multiple of 16, up to 1024; k: 1 or 4. No two shapes share a size.
fn shape_of(len: usize) -> Option<(usize, usize)> {
    [1, 4].into_iter().flat_map(|k| (16..=1024).step_by(16).map(move |h| (h, k))).find(|&(h, k)| {
        let bytes = 2 * (k * 768 * h + h + 2 * h + 1);
        len == bytes || len == bytes.div_ceil(64) * 64
    })
}

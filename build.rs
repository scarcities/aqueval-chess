//! Copies the net named by `EVALFILE` (default: the current net in `nets/`) into OUT_DIR so
//! `nnue` builds can embed it. Without the `nnue` feature, or with `EVALFILE=""`, an empty
//! file is written (no net). The hidden width is read off the net's size and written to
//! `nnue_hidden.rs`, so a net of any supported width builds without code changes.

use std::{env, fs, path::PathBuf};

/// Net embedded by default; CHANGELOG.md records which net each build uses.
const DEFAULT_NET: &str = "nets/aqueval-gen3aux512-f28729f0.nnue";

fn main() {
    println!("cargo:rerun-if-env-changed=EVALFILE");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("embedded.nnue");
    let net = match env::var("EVALFILE") {
        Ok(p) => Some(p).filter(|p| !p.is_empty()),
        Err(_) => Some(format!("{}/{DEFAULT_NET}", env::var("CARGO_MANIFEST_DIR").unwrap())),
    };
    match net {
        Some(path) if env::var_os("CARGO_FEATURE_NNUE").is_some() => {
            println!("cargo:rerun-if-changed={path}");
            fs::copy(&path, &out).unwrap_or_else(|e| panic!("EVALFILE {path}: {e}"));
        }
        _ => fs::write(&out, []).unwrap(),
    }
    let len = fs::metadata(&out).unwrap().len() as usize;
    let hidden = if len == 0 { 256 } else { hidden_of(len).unwrap_or_else(|| panic!("net of {len} bytes matches no hidden width")) };
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("nnue_hidden.rs"), hidden.to_string()).unwrap();
}

/// Hidden width h (multiple of 16, up to 1024) whose net is `len` bytes: i16 words for
/// 768·h feature weights, h biases, 2·h output weights and one output bias, padded to 64 bytes.
fn hidden_of(len: usize) -> Option<usize> {
    (16..=1024).step_by(16).find(|h| {
        let bytes = 2 * (768 * h + h + 2 * h + 1);
        len == bytes || len == bytes.div_ceil(64) * 64
    })
}

pub mod types;
pub mod movegen;
pub mod board;
pub mod perft;
pub mod search;
pub mod uci;
pub mod bench;
pub mod nnue;
pub mod datagen;

#[cfg(target_arch = "wasm32")]
mod web;

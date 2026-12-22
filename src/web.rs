//! Browser adapter: the C ABI that aqueval.com calls from a web worker (docs/WEB.md).
//! Built for wasm32 only. One worker owns the module: calls are synchronous and never overlap,
//! which is what makes the `static mut` state below sound.
use std::fmt::Write;
use std::ptr::{addr_of, addr_of_mut};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::board::Board;
use crate::movegen::types::{Move, MoveList};
use crate::search::{self, tt::TranspositionTable, SearchInfo, SearchLimits};
use crate::types::PieceType;

#[link(wasm_import_module = "env")]
extern "C" {
    fn now_ms() -> f64;
    /// Called after every finished search depth with a JSON object (UTF-8, valid during the call).
    fn on_info(ptr: *const u8, len: usize);
}

/// `std::time::Instant` panics on wasm32-unknown-unknown; the host's clock replaces it.
#[derive(Clone, Copy, Debug)]
pub struct Instant(f64);

impl Instant {
    pub fn now() -> Self {
        Self(unsafe { now_ms() })
    }

    pub fn elapsed(&self) -> Duration {
        Duration::from_secs_f64(((unsafe { now_ms() } - self.0) / 1000.0).max(0.0))
    }
}

struct Game {
    board: Board,
    tt: TranspositionTable,
    last: String,
    score: i32,
    depth: usize,
    nodes: u64,
}

static mut GAME: Option<Game> = None;
static mut INPUT: [u8; 4096] = [0; 4096];
static mut OUTPUT: String = String::new();

unsafe fn game() -> Option<&'static mut Game> {
    let game: &mut Option<Game> = &mut *addr_of_mut!(GAME);
    game.as_mut()
}

unsafe fn input(len: usize) -> Option<&'static str> {
    if len > 4096 {
        return None;
    }
    std::str::from_utf8(std::slice::from_raw_parts(addr_of!(INPUT).cast(), len)).ok()
}

/// Same rule as the website shows: no mate is possible with this material.
fn dead_material(b: &Board) -> bool {
    let mut minors = Vec::new();
    for sq in 0..64u8 {
        match b.piece_at(sq).map(|p| p.piece_type) {
            Some(PieceType::Pawn | PieceType::Rook | PieceType::Queen) => return false,
            Some(pt @ (PieceType::Bishop | PieceType::Knight)) => minors.push((pt, (sq / 8 + sq % 8) % 2)),
            _ => {}
        }
    }
    minors.len() <= 1 || minors.iter().all(|&(pt, shade)| pt == PieceType::Bishop && shade == minors[0].1)
}

fn outcome(b: &Board, moves: &MoveList) -> &'static str {
    if moves.is_empty() {
        if b.is_in_check() { "mate" } else { "stalemate" }
    } else if b.is_repetition() {
        "repetition"
    } else if b.halfmove_clock() >= 100 {
        "fifty"
    } else if dead_material(b) {
        "material"
    } else {
        ""
    }
}

fn legal(b: &mut Board) -> MoveList {
    let mut moves = MoveList::new();
    b.generate_legal_moves(&mut moves);
    moves
}

fn uci_list(moves: &[Move]) -> String {
    moves.iter().map(|m| format!("\"{}\"", m.to_uci())).collect::<Vec<_>>().join(",")
}

#[no_mangle]
pub unsafe extern "C" fn input_ptr() -> *mut u8 {
    addr_of_mut!(INPUT).cast()
}

#[no_mangle]
pub unsafe extern "C" fn output_len() -> usize {
    let out: &String = &*addr_of!(OUTPUT);
    out.len()
}

/// Starts a game from the FEN in the input buffer (empty: the start position).
#[no_mangle]
pub unsafe extern "C" fn reset(len: usize) -> u32 {
    let Some(fen) = input(len) else { return 0 };
    let board = if fen.is_empty() { Ok(Board::startpos()) } else { Board::from_fen(fen) };
    let Ok(board) = board else { return 0 };
    GAME = Some(Game { board, tt: TranspositionTable::new(16), last: String::new(), score: 0, depth: 0, nodes: 0 });
    1
}

/// Plays the UCI move in the input buffer if it is legal and the game is not over.
#[no_mangle]
pub unsafe extern "C" fn play(len: usize) -> u32 {
    let (Some(uci), Some(g)) = (input(len), game()) else { return 0 };
    let moves = legal(&mut g.board);
    if !outcome(&g.board, &moves).is_empty() {
        return 0;
    }
    let Some(m) = moves.as_slice().iter().copied().find(|m| m.to_uci() == uci) else { return 0 };
    g.board.make_move(m);
    g.last = uci.into();
    g.depth = 0;
    g.nodes = 0;
    1
}

/// Searches for `ms` milliseconds, reporting each depth through `on_info`, and plays the move.
#[no_mangle]
pub unsafe extern "C" fn think(ms: u32) -> u32 {
    let Some(g) = game() else { return 0 };
    let moves = legal(&mut g.board);
    if !outcome(&g.board, &moves).is_empty() {
        return 0;
    }
    let time = Duration::from_millis(ms.clamp(50, 5000) as u64);
    let limits = SearchLimits {
        time_limits: search::time::TimeLimits { soft_limit: Some(time), hard_limit: Some(time) },
        ..Default::default()
    };
    let root = g.board.clone();
    let report = |info: &SearchInfo| {
        // The position at the end of the expected line: what this depth's score is about.
        let mut leaf = root.clone();
        for &m in &info.pv {
            leaf.make_move(m);
        }
        let json = format!(
            "{{\"depth\":{},\"score\":\"{}\",\"nodes\":{},\"pv\":[{}],\"leaf\":\"{}\"}}",
            info.depth, info.score_str, info.nodes, uci_list(&info.pv), leaf.to_fen()
        );
        on_info(json.as_ptr(), json.len());
    };
    let r = search::search(&mut g.board, &limits, &AtomicBool::new(false), Some(&report), &mut g.tt);
    g.last = r.best_move.to_uci();
    g.score = r.score;
    g.depth = r.depth;
    g.nodes = r.nodes;
    g.board.make_move(r.best_move);
    1
}

/// Writes the game state as JSON to the output buffer.
#[no_mangle]
pub unsafe extern "C" fn snapshot() -> *const u8 {
    let g = game().expect("reset was called");
    let moves = legal(&mut g.board);
    let out = &mut *addr_of_mut!(OUTPUT);
    out.clear();
    let _ = write!(
        out,
        "{{\"fen\":\"{}\",\"legal\":[{}],\"check\":{},\"outcome\":\"{}\",\"last\":\"{}\",\"score\":{},\"depth\":{},\"nodes\":{},\"nnue\":{}}}",
        g.board.to_fen(),
        uci_list(moves.as_slice()),
        g.board.is_in_check(),
        outcome(&g.board, &moves),
        g.last,
        g.score,
        g.depth,
        g.nodes,
        crate::nnue::active().is_some()
    );
    out.as_ptr()
}

/// The embedded net file, so that the page can show the very weights the engine uses.
#[no_mangle]
pub extern "C" fn net_ptr() -> *const u8 {
    crate::nnue::embedded_bytes().as_ptr()
}

#[no_mangle]
pub extern "C" fn net_len() -> usize {
    crate::nnue::embedded_bytes().len()
}

/// Static NNUE evaluation (centipawns, side to move) of the current position, without search.
/// The build check compares the page's own forward pass with it.
#[no_mangle]
pub unsafe extern "C" fn static_eval() -> i32 {
    let g = game().expect("reset was called");
    crate::nnue::active().expect("embedded net").evaluate_from_scratch(&g.board)
}

#[no_mangle]
pub unsafe extern "C" fn count_nodes(depth: u32) -> u64 {
    crate::perft::perft(&mut game().expect("reset was called").board, depth.min(6) as usize)
}

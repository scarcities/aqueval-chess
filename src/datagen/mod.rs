//! Self-play data generation for NNUE training.
//!
//! Each thread plays games from a few random opening moves, searching every move to a soft
//! node limit, and writes one line per kept position:
//!
//! ```text
//! <FEN> | <score> | <result>
//! ```
//!
//! with the score in centipawns and the result (1.0 / 0.5 / 0.0) both from White's view,
//! the text format bullet's converter reads (and `scripts/nnue/train.py`).
//! Kept positions: not in check, best move quiet (no capture, no promotion), no mate score.
//! The search uses whatever eval is active, so an `nnue` build with a net generates data
//! with that net (the reinforcement loop in docs/NNUE.md).

use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::board::zobrist::SplitMix64;
use crate::board::Board;
use crate::movegen::types::MoveList;
use crate::search::tt::TranspositionTable;
use crate::search::{search, SearchLimits, MATE_THRESHOLD};
use crate::search::insufficient_material;
use crate::types::Color;

#[derive(Clone, Debug)]
pub struct DatagenConfig {
    pub out_dir: PathBuf,
    pub threads: usize,
    /// Total games over all threads.
    pub games: u64,
    /// Soft node limit per move; the hard limit is ten times this.
    pub soft_nodes: u64,
    pub seed: u64,
    /// Random plies at the start of each game (one more on odd seeds of the game RNG).
    pub random_plies: usize,
    pub hash_mb: usize,
    /// Start positions (from an opening book); empty = the start position. The random plies
    /// are played after a randomly chosen one.
    pub book: Vec<Board>,
}

impl Default for DatagenConfig {
    fn default() -> Self {
        Self {
            out_dir: PathBuf::from("data"),
            threads: 1,
            games: 1000,
            soft_nodes: 5000,
            seed: 1,
            random_plies: 8,
            hash_mb: 16,
            book: Vec::new(),
        }
    }
}

/// Openings whose first search is beyond this are discarded as unbalanced.
const MAX_OPENING_SCORE: i32 = 400;
/// Adjudicate a win when the score stays beyond ±WIN_SCORE for the same side this many plies.
const WIN_SCORE: i32 = 2000;
const WIN_PLIES: u32 = 6;
/// Adjudicate a draw after DRAW_FROM_PLY when |score| ≤ DRAW_SCORE for DRAW_PLIES plies.
const DRAW_FROM_PLY: u32 = 80;
// 20, not 10: the net scores dead draws at up to ~15 cp for the side to move (tempo).
const DRAW_SCORE: i32 = 20;
const DRAW_PLIES: u32 = 12;
const MAX_GAME_PLIES: u32 = 400;
/// Each move's soft node limit is drawn from ±NODE_JITTER_PCT % around the configured one,
/// so the same position does not always get the same search (more varied games and labels).
const NODE_JITTER_PCT: u64 = 30;

struct Game {
    /// (FEN, score from White's view)
    positions: Vec<(String, i32)>,
    /// 1.0 White won, 0.5 draw, 0.0 Black won.
    result: f32,
}

/// Plays random opening moves; None if the game ended during them.
fn random_opening(rng: &mut SplitMix64, mut board: Board, plies: usize) -> Option<Board> {
    for _ in 0..plies {
        let mut moves = MoveList::new();
        board.generate_legal_moves(&mut moves);
        if moves.is_empty() {
            return None;
        }
        let m = moves.as_slice()[(rng.next_u64() % moves.len() as u64) as usize];
        board.make_move(m);
    }
    let mut moves = MoveList::new();
    board.generate_legal_moves(&mut moves);
    (!moves.is_empty()).then_some(board)
}

fn play_game(rng: &mut SplitMix64, tt: &mut TranspositionTable, cfg: &DatagenConfig) -> Option<Game> {
    let plies = cfg.random_plies + (rng.next_u64() & 1) as usize;
    let start = if cfg.book.is_empty() {
        Board::startpos()
    } else {
        cfg.book[(rng.next_u64() % cfg.book.len() as u64) as usize].clone()
    };
    let mut board = random_opening(rng, start, plies)?;
    tt.clear();
    let stop = AtomicBool::new(false);
    let mut positions = Vec::new();
    let (mut win_streak, mut win_side, mut draw_streak) = (0, Color::White, 0);

    for ply in 0.. {
        let stm = board.side_to_move;
        let mut moves = MoveList::new();
        board.generate_legal_moves(&mut moves);
        if moves.is_empty() {
            let result = if !board.is_in_check() {
                0.5
            } else if stm == Color::White {
                0.0
            } else {
                1.0
            };
            return Some(Game { positions, result });
        }
        if board.halfmove_clock >= 100 || board.is_repetition() || insufficient_material(&board) || ply >= MAX_GAME_PLIES {
            return Some(Game { positions, result: 0.5 });
        }

        let soft = cfg.soft_nodes * (100 - NODE_JITTER_PCT + rng.next_u64() % (2 * NODE_JITTER_PCT + 1)) / 100;
        let limits = SearchLimits { soft_nodes: Some(soft), nodes: Some(soft * 10), ..Default::default() };
        stop.store(false, Ordering::Relaxed);
        let res = search(&mut board, &limits, &stop, None, tt);
        let score = res.score;
        if ply == 0 && score.abs() > MAX_OPENING_SCORE {
            return None;
        }

        // Adjudication, with the score from the side to move's view.
        let leader = if score > 0 { stm } else { !stm };
        if score.abs() >= WIN_SCORE {
            win_streak = if leader == win_side { win_streak + 1 } else { 1 };
            win_side = leader;
        } else {
            win_streak = 0;
        }
        draw_streak = if ply >= DRAW_FROM_PLY && score.abs() <= DRAW_SCORE { draw_streak + 1 } else { 0 };
        if win_streak >= WIN_PLIES {
            let result = if win_side == Color::White { 1.0 } else { 0.0 };
            return Some(Game { positions, result });
        }
        if draw_streak >= DRAW_PLIES {
            return Some(Game { positions, result: 0.5 });
        }

        let best = res.best_move;
        if !board.is_in_check() && !best.is_capture() && !best.is_promotion() && score.abs() < MATE_THRESHOLD {
            let white_score = if stm == Color::White { score } else { -score };
            positions.push((board.to_fen(), white_score));
        }
        board.make_move(best);
    }
    unreachable!()
}

fn worker(id: usize, games: u64, cfg: &DatagenConfig, done_games: &AtomicU64, done_positions: &AtomicU64) -> std::io::Result<()> {
    let path = cfg.out_dir.join(format!("data_s{}_t{}.txt", cfg.seed, id));
    // Never append: a rerun with the same seed replays the same games (duplicates). A new run
    // needs a new seed or output directory.
    let file = OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| {
        std::io::Error::new(e.kind(), format!("{}: {e} (use a new --seed or output directory)", path.display()))
    })?;
    let mut out = BufWriter::new(file);
    let mut rng = worker_rng(cfg.seed, id);
    let mut tt = TranspositionTable::new(cfg.hash_mb);
    let mut played = 0;
    while played < games {
        let Some(game) = play_game(&mut rng, &mut tt, cfg) else {
            continue;
        };
        for (fen, score) in &game.positions {
            writeln!(out, "{fen} | {score} | {:.1}", game.result)?;
        }
        // Whole games on disk: a killed run leaves no half-written line.
        out.flush()?;
        played += 1;
        done_games.fetch_add(1, Ordering::Relaxed);
        done_positions.fetch_add(game.positions.len() as u64, Ordering::Relaxed);
    }
    out.flush()
}

/// Runs data generation with `cfg.threads` threads, printing progress every 10 seconds.
pub fn run(cfg: &DatagenConfig) -> std::io::Result<()> {
    std::fs::create_dir_all(&cfg.out_dir)?;
    let threads = cfg.threads.max(1);
    let done_games = Arc::new(AtomicU64::new(0));
    let done_positions = Arc::new(AtomicU64::new(0));
    let start = Instant::now();
    println!(
        "datagen: {} games, {} threads, {} soft nodes, seed {}, output {}",
        cfg.games,
        threads,
        cfg.soft_nodes,
        cfg.seed,
        cfg.out_dir.display()
    );

    let handles: Vec<_> = (0..threads)
        .map(|id| {
            let games = cfg.games / threads as u64 + u64::from((id as u64) < cfg.games % threads as u64);
            let (cfg, g, p) = (cfg.clone(), done_games.clone(), done_positions.clone());
            std::thread::spawn(move || worker(id, games, &cfg, &g, &p))
        })
        .collect();

    let report = |final_line: bool| {
        let secs = start.elapsed().as_secs_f64().max(1e-3);
        let (g, p) = (done_games.load(Ordering::Relaxed), done_positions.load(Ordering::Relaxed));
        println!(
            "{}games {g}/{} | positions {p} | {:.0} pos/s | {:.0} s",
            if final_line { "done: " } else { "" },
            cfg.games,
            p as f64 / secs,
            secs
        );
    };
    let mut last_report = Instant::now();
    while !handles.iter().all(|h| h.is_finished()) {
        std::thread::sleep(Duration::from_millis(200));
        if last_report.elapsed() >= Duration::from_secs(10) {
            report(false);
            last_report = Instant::now();
        }
    }
    for h in handles {
        h.join().expect("datagen thread panicked")?;
    }
    report(true);
    Ok(())
}

/// Random stream of worker `id` for run `seed`. SplitMix64 only adds a constant per step, so
/// starting states on that lattice (as seed·constant ^ id was) give the same stream shifted by
/// a few steps: runs with neighbouring seeds then replayed each other's games (gen-2: ~30 % of
/// positions duplicated). Hashing seed and id gives unrelated 64-bit starting states.
fn worker_rng(seed: u64, id: usize) -> SplitMix64 {
    let mixed = SplitMix64::new(seed).next_u64();
    SplitMix64::new(SplitMix64::new(mixed ^ id as u64).next_u64())
}

#[cfg(test)]
mod tests {
    #[test]
    fn worker_streams_do_not_overlap() {
        // Neighbouring seeds and threads, as the gen-2 runs used: no value may appear in two streams.
        let mut seen = std::collections::HashSet::new();
        for seed in 20261216..20261220 {
            for id in 0..10 {
                let mut rng = super::worker_rng(seed, id);
                for _ in 0..2000 {
                    assert!(seen.insert(rng.next_u64()), "streams of seed {seed} overlap (thread {id})");
                }
            }
        }
    }

    use super::*;

    #[test]
    fn insufficient_material_cases() {
        assert!(insufficient_material(&Board::from_fen("8/8/4k3/8/8/3NK3/8/8 w - - 0 1").unwrap()));
        assert!(insufficient_material(&Board::from_fen("8/8/4k3/8/8/4K3/8/8 w - - 0 1").unwrap()));
        assert!(!insufficient_material(&Board::from_fen("8/8/4k3/8/8/2BNK3/8/8 w - - 0 1").unwrap()));
        assert!(!insufficient_material(&Board::from_fen("8/8/4k3/8/8/4K3/4P3/8 w - - 0 1").unwrap()));
    }

    #[test]
    fn short_run_writes_valid_lines() {
        let dir = std::env::temp_dir().join(format!("aqueval-datagen-test-{}", std::process::id()));
        let cfg = DatagenConfig { out_dir: dir.clone(), threads: 2, games: 2, soft_nodes: 300, seed: 3, ..Default::default() };
        run(&cfg).unwrap();
        let mut lines = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            for line in std::fs::read_to_string(entry.unwrap().path()).unwrap().lines() {
                let parts: Vec<&str> = line.split(" | ").collect();
                assert_eq!(parts.len(), 3, "{line}");
                Board::from_fen(parts[0]).unwrap();
                assert!(parts[1].parse::<i32>().unwrap().abs() < MATE_THRESHOLD);
                assert!(["1.0", "0.5", "0.0"].contains(&parts[2]), "{line}");
                lines += 1;
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(lines > 0);
    }
}

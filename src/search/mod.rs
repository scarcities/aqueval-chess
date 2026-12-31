pub mod evaluator;
mod lmr;
pub mod time;
pub mod see;
pub mod tt;
pub mod params;
use params as tp;

use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::board::Board;
use crate::movegen::types::{Move, MoveList};
use crate::perft::calculate_nps;
use crate::search::evaluator::Evaluator;
use crate::types::{Color, PieceType};
use crate::search::time::TimeLimits;
use crate::search::see::{piece_value, see_ge};
use crate::search::tt::{Bound, TranspositionTable, TtEntry};

/// Soft limit in percent by how many iterations in a row kept the same best move (from depth 6):
/// a changing best move gets more time (up to the hard limit), a settled one less.
const STABILITY_PCT: [u32; 5] = [250, 120, 90, 80, 75];

/// Soft limit in percent when the score is `best` now, was `last` after our previous move and `older` three
/// iterations ago (centipawns): trouble deserves more time, a rising score needs less.
fn falling_pct(best: i32, last: Option<i32>, older: Option<i32>) -> u32 {
    let fall = |then: Option<i32>| then.map_or(0, |s| s - best);
    (100 + 2 * (fall(last) + fall(older)) / 3).clamp(70, 170) as u32
}

pub const MATE_SCORE: i32 = 30000;
pub const MATE_THRESHOLD: i32 = 25000;

#[derive(Clone, Debug, Default)]
pub struct SearchLimits {
    pub depth: Option<usize>,
    pub nodes: Option<u64>,
    /// Do not start another iteration once this many nodes are searched (data generation).
    pub soft_nodes: Option<u64>,
    pub time_limits: TimeLimits,
    pub infinite: bool,
    /// Set by `go ponder`: the time limits only start counting at `ponderhit`.
    pub ponder: Option<Arc<PonderState>>,
    pub searchmoves: Option<Vec<Move>>,
    /// UCI `Contempt` in centipawns: a draw scores −contempt for the side to move at the root.
    pub contempt: i32,
    /// UCI `Threads`; 0 counts as 1.
    pub threads: usize,
}

/// Shared between the UCI thread, which signals `ponderhit`, and the search.
#[derive(Debug)]
pub struct PonderState {
    base: Instant,
    /// Nanoseconds after `base` at which `ponderhit` arrived; `u64::MAX` while pondering.
    hit_ns: AtomicU64,
}

impl Default for PonderState {
    fn default() -> Self {
        Self { base: Instant::now(), hit_ns: AtomicU64::new(u64::MAX) }
    }
}

impl PonderState {
    pub fn hit(&self) {
        self.hit_ns.store(self.base.elapsed().as_nanos() as u64, Ordering::SeqCst);
    }

    fn pondering(&self) -> bool {
        self.hit_ns.load(Ordering::Relaxed) == u64::MAX
    }

    /// Time since `ponderhit`, `None` while still pondering.
    fn since_hit(&self) -> Option<Duration> {
        let hit = self.hit_ns.load(Ordering::Relaxed);
        (hit != u64::MAX).then(|| self.base.elapsed().saturating_sub(Duration::from_nanos(hit)))
    }
}

/// Time that counts against the limits: from the start, or from `ponderhit` (none before it).
fn time_used(limits: &SearchLimits, start: Instant) -> Option<Duration> {
    match &limits.ponder {
        Some(p) => p.since_hit(),
        None => Some(start.elapsed()),
    }
}

/// `go infinite` and a ponder search before `ponderhit` must not return until stopped.
fn must_wait(limits: &SearchLimits) -> bool {
    limits.infinite || limits.ponder.as_ref().is_some_and(|p| p.pondering())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchResult {
    pub best_move: Move,
    /// Expected reply from the TT, for `bestmove ... ponder ...`; `Move::NULL` if unknown.
    pub ponder_move: Move,
    pub score: i32,
    pub depth: usize,
    pub nodes: u64,
}

#[derive(Clone, Debug)]
pub struct SearchInfo {
    pub depth: usize,
    pub score_str: String,
    pub nodes: u64,
    pub nps: u64,
    pub time_ms: u64,
    pub hashfull: u64,
    /// The best move, then the replies the TT knows.
    pub pv: Vec<Move>,
}

struct SearchStats<'a> {
    /// Nodes of this thread.
    nodes: u64,
    start_time: Instant,
    /// Nodes of every thread, written now and then by its owner; only the main thread reads them.
    shared: &'a [AtomicU64],
    id: usize,
}

impl SearchStats<'_> {
    /// Nodes of all threads, exact for this one.
    fn total(&self) -> u64 {
        let others = self.shared.iter().enumerate().filter(|&(i, _)| i != self.id);
        self.nodes + others.map(|(_, n)| n.load(Ordering::Relaxed)).sum::<u64>()
    }
}

/// Formats evaluation score for UCI info output:
/// `cp <x>` or `mate <y>` (where y is moves to mate, positive if winning).
pub fn format_score(score: i32) -> String {
    if score > MATE_THRESHOLD {
        let moves_to_mate = (MATE_SCORE - score + 1) / 2;
        format!("mate {}", moves_to_mate)
    } else if score < -MATE_THRESHOLD {
        let moves_to_mate = -((MATE_SCORE + score + 1) / 2);
        format!("mate {}", moves_to_mate)
    } else {
        format!("cp {}", score)
    }
}

struct SearchContext<'a, 's> {
    stop_flag: &'a AtomicBool,
    limits: &'a SearchLimits,
    stats: &'a mut SearchStats<'s>,
    tt: &'a TranspositionTable,
    heur: &'a mut Heuristics,
    eval: &'a mut Evaluator,
    /// `board.history.len()` at the root: history entries from here on belong to the search path.
    root_history: usize,
    /// Depth of the current iteration; singular extensions stop at ply 2 · root_depth.
    root_depth: usize,
}

const MAX_PLY: usize = 128;
const CONT_MAX: i32 = 16384;
const HIST_MAX: i32 = 16384;
const NO_PIECE: usize = 12;
const NO_EVAL: i32 = i32::MIN;
const CORR_SIZE: usize = 16384;
/// Where the entries by the last two moves start in the correction history.
const CORR_MOVES: usize = 2 * 3 * CORR_SIZE;
const CORR_GRAIN: i32 = 256;
const CORR_MAX: i32 = 128 * CORR_GRAIN;

/// Index of the current pawn structure in the correction table (14-bit multiplicative hash).
fn pawn_index(board: &Board) -> usize {
    let pawns = board.pieces[PieceType::Pawn.index()];
    let w = (pawns & board.colors[Color::White.index()]).0;
    let b = (pawns & board.colors[Color::Black.index()]).0;
    ((w.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F)) >> 50) as usize
}

/// Index of one side's pieces other than pawns (king included), hashed like `pawn_index`.
fn piece_index(board: &Board, color: Color) -> usize {
    const MUL: [u64; 5] = [
        0x9E37_79B9_7F4A_7C15,
        0xC2B2_AE3D_27D4_EB4F,
        0x1656_67B1_9E37_79F9,
        0xD6E8_FEB8_6659_FD93,
        0xA076_1D64_78BD_642F,
    ];
    let own = board.colors[color.index()];
    let hash = (0..5).fold(0u64, |h, i| h ^ (board.pieces[i + 1] & own).0.wrapping_mul(MUL[i]));
    (hash >> 50) as usize
}

/// Where a position's entries are in the correction history: the array and how many of it count.
#[derive(Default)]
struct CorrSlots([usize; 4], usize);

impl CorrSlots {
    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0[..self.1].iter().copied()
    }
}

/// Quiet-move ordering data: two killers per ply and butterfly history indexed by
/// [side][threat class][from][to]. Boxed once per game (kept in the TT between `go`s), never allocated in the tree.
pub(crate) struct Heuristics {
    killers: [[Move; 2]; MAX_PLY],
    history: [[[[i16; 64]; 64]; 4]; 2],
    /// Squares the opponent attacks at each ply on the current path, for `threat_class`; 0 until
    /// `find_threats` (a capture that cuts never needs them).
    threats_at: [u64; MAX_PLY],
    /// Move made at each ply on the current path (NULL for a null move), for counter moves.
    moves_at: [Move; MAX_PLY],
    /// Counter move: the quiet move that last refuted [previous piece (colour·6 + type)][previous to].
    counter: [[Move; 64]; 12],
    /// Moving piece (colour·6 + type) of `moves_at[ply]`; NO_PIECE for a null move.
    piece_at_ply: [usize; MAX_PLY],
    /// Static eval per ply on the current path (NO_EVAL when in check), for "improving".
    eval_at: [i32; MAX_PLY],
    /// Correction history [side][table][hash], tables: pawn structure, White's pieces, Black's
    /// pieces; then [last piece][last to][piece before][to before]. Their sum is the learned
    /// (search − static eval) in 1/CORR_GRAIN centipawns, added to the static eval.
    corr: Vec<i32>,
    /// Continuation history [prev piece][prev to][piece][to], flat, shared by the 1- and 2-ply lookups.
    cont: Vec<i16>,
    /// `null_at[ply]`: the move made at `ply` was a null move (no two in a row).
    null_at: [bool; MAX_PLY],
    /// `excluded[ply]`: move skipped at `ply` during a singular-extension search (NULL if none).
    excluded: [Move; MAX_PLY],
    /// Nodes that failed high at each ply since its grandparent was entered.
    cut_count: [u32; MAX_PLY],
    /// Score of the previous `go` of this game.
    last_score: Option<i32>,
}

/// Squares attacked by the pawns of `by`.
fn pawn_attacks(board: &Board, by: Color) -> u64 {
    let pawns = board.pieces[PieceType::Pawn.index()] & board.colors[by.index()];
    match by {
        Color::White => (pawns.shift_north_east() | pawns.shift_north_west()).0,
        Color::Black => (pawns.shift_south_east() | pawns.shift_south_west()).0,
    }
}

/// History bonus of a cutoff at `depth`: linear, so that shallow cutoffs count for more than with a square.
fn hist_bonus(depth: usize) -> i32 {
    (tp::HIST_MUL() * depth as i32 - tp::HIST_SUB()).clamp(0, tp::HIST_MAX())
}

impl Heuristics {
    fn new() -> Box<Self> {
        Box::new(Self {
            killers: [[Move::NULL; 2]; MAX_PLY],
            history: [[[[0; 64]; 64]; 4]; 2],
            threats_at: [0; MAX_PLY],
            moves_at: [Move::NULL; MAX_PLY],
            counter: [[Move::NULL; 64]; 12],
            piece_at_ply: [NO_PIECE; MAX_PLY],
            eval_at: [NO_EVAL; MAX_PLY],
            corr: vec![0; CORR_MOVES + 768 * 768],
            cont: vec![0; 12 * 64 * 12 * 64],
            null_at: [false; MAX_PLY],
            excluded: [Move::NULL; MAX_PLY],
            cut_count: [0; MAX_PLY],
            last_score: None,
        })
    }

    /// Start of a new `go` with tables from the previous one: history halves, killers and the
    /// per-path data restart; counter moves and correction history stay.
    fn age(&mut self) {
        self.history.iter_mut().flatten().flatten().flatten().for_each(|h| *h /= 2);
        self.cont.iter_mut().for_each(|h| *h /= 2);
        self.killers = [[Move::NULL; 2]; MAX_PLY];
    }

    /// Records a quiet move that caused a beta cutoff: killer, history bonus for it and a
    /// malus for the quiets tried before it.
    fn update(&mut self, side: usize, ply: usize, m: Move, tried: &[Move], depth: usize) {
        if self.killers[ply][0] != m {
            self.killers[ply][1] = self.killers[ply][0];
            self.killers[ply][0] = m;
        }
        let bonus = hist_bonus(depth);
        for &q in tried {
            let b = if q == m { bonus } else { -bonus };
            let class = self.threat_class(ply, q);
            let h = &mut self.history[side][class][q.from_sq() as usize][q.to_sq() as usize];
            // Gravity: entries saturate at ±HIST_MAX.
            *h = (*h as i32 + b - *h as i32 * b.abs() / HIST_MAX) as i16;
        }
    }

    /// Fills in `threats_at[ply]` for this position unless it is there already.
    fn find_threats(&mut self, board: &Board, ply: usize) {
        if self.threats_at[ply] == 0 {
            self.threats_at[ply] = board.attacks_of(!board.side_to_move).0;
        }
    }

    /// 2 if the opponent attacks the origin of `m`, plus 1 if they attack its target.
    fn threat_class(&self, ply: usize, m: Move) -> usize {
        let t = self.threats_at[ply];
        ((t >> m.from_sq() & 1) * 2 + (t >> m.to_sq() & 1)) as usize
    }

    /// Slot of the counter move to the previous move, if there was a real previous move.
    fn counter_slot(&mut self, board: &Board, ply: usize) -> Option<&mut Move> {
        let prev = *self.moves_at.get(ply.checked_sub(1)?)?;
        let piece = board.piece_at(prev.to_sq()).filter(|_| prev != Move::NULL)?;
        Some(&mut self.counter[piece.color.index() * 6 + piece.piece_type.index()][prev.to_sq() as usize])
    }

    /// Records the move about to be made at `ply` (NULL for a null move).
    fn record(&mut self, board: &Board, ply: usize, m: Move) {
        self.moves_at[ply] = m;
        self.piece_at_ply[ply] = board
            .piece_at(m.from_sq())
            .filter(|_| m != Move::NULL)
            .map_or(NO_PIECE, |p| p.color.index() * 6 + p.piece_type.index());
    }

    /// The part of `cont` for replies to the move made `back` plies earlier, if any: [piece][to].
    fn cont_row(&self, ply: usize, back: usize) -> Option<std::ops::Range<usize>> {
        let prev_ply = ply.checked_sub(back)?;
        let prev_piece = self.piece_at_ply[prev_ply];
        let start = (prev_piece * 64 + self.moves_at[prev_ply].to_sq() as usize) * 768;
        (prev_piece != NO_PIECE).then_some(start..start + 768)
    }

    /// Index of `m` in a `cont_row`.
    fn cont_col(board: &Board, m: Move) -> Option<usize> {
        let piece = board.piece_at(m.from_sq())?;
        Some((piece.color.index() * 6 + piece.piece_type.index()) * 64 + m.to_sq() as usize)
    }

    /// Ordering key of a quiet move by killers, counter move and history. Looks up what all
    /// quiet moves of the node share only once.
    fn quiet_key<'a>(&'a self, board: &'a Board, counter: Move, ply: usize) -> impl Fn(Move) -> i32 + 'a {
        let [k0, k1] = self.killers[ply];
        let history = &self.history[board.side_to_move.index()];
        let rows = [1, 2].map(|back| self.cont_row(ply, back).map(|r| &self.cont[r]));
        // A knight, bishop, rook or queen should leave the attack of a pawn and not walk into one.
        let pawn_attacks = pawn_attacks(board, !board.side_to_move);
        let safety = move |m: Move| {
            let heavier = board.piece_at(m.from_sq()).is_some_and(|p| !matches!(p.piece_type, PieceType::Pawn | PieceType::King));
            if heavier { 8_000 * ((pawn_attacks >> m.from_sq() & 1) as i32 - (pawn_attacks >> m.to_sq() & 1) as i32) } else { 0 }
        };
        move |m| {
            let col = Self::cont_col(board, m).unwrap_or(0);
            let cont: i32 = rows.iter().flatten().map(|row| row[col] as i32).sum();
            // Killers and the counter move get a head start, a move with a much better history still passes them.
            let bonus = if m == k0 {
                16_000
            } else if m == k1 {
                10_000
            } else if m == counter {
                8_000
            } else {
                0
            };
            history[self.threat_class(ply, m)][m.from_sq() as usize][m.to_sq() as usize] as i32 + 2 * cont + bonus + safety(m)
        }
    }

    /// Rewards the quiet move that failed high and punishes the quiets tried before it,
    /// for the 1-ply and 2-ply continuations.
    fn update_cont(&mut self, board: &Board, ply: usize, best: Move, tried: &[Move], depth: usize) {
        let bonus = hist_bonus(depth);
        for &m in tried {
            let b = if m == best { bonus } else { -bonus };
            for back in [1, 2] {
                if let (Some(row), Some(col)) = (self.cont_row(ply, back), Self::cont_col(board, m)) {
                    let h = &mut self.cont[row.start + col];
                    // Gravity: entries saturate at ±CONT_MAX instead of growing without bound.
                    *h = (*h as i32 + b - *h as i32 * b.abs() / CONT_MAX) as i16;
                }
            }
        }
    }

    /// The entries of this position: pawns, White's pieces, Black's pieces, and the last two
    /// moves unless one is missing (start of the path, null move).
    fn corr_slots(&self, board: &Board, ply: usize) -> CorrSlots {
        let side = board.side_to_move.index() * 3 * CORR_SIZE;
        let moves = self.corr_moves_slot(ply);
        let slots = [
            side + pawn_index(board),
            side + CORR_SIZE + piece_index(board, Color::White),
            side + 2 * CORR_SIZE + piece_index(board, Color::Black),
            moves.unwrap_or(0),
        ];
        CorrSlots(slots, 3 + moves.is_some() as usize)
    }

    /// The entry by the last two moves before `ply`.
    fn corr_moves_slot(&self, ply: usize) -> Option<usize> {
        let made = |back: usize| {
            let p = ply.checked_sub(back)?;
            (self.piece_at_ply[p] != NO_PIECE).then(|| self.piece_at_ply[p] * 64 + self.moves_at[p].to_sq() as usize)
        };
        Some(CORR_MOVES + made(1)? * 768 + made(2)?)
    }

    /// Starts loading the child's entry by the last two moves, known as soon as the move at `ply` is
    /// recorded: that part of the table (2.3 MB) rarely sits in a near cache.
    fn prefetch_corr(&self, ply: usize) {
        if let Some(i) = self.corr_moves_slot(ply + 1) {
            crate::nnue::simd::prefetch(self.corr.as_ptr().wrapping_add(i));
        }
    }

    fn prefetch_slots(&self, slots: &CorrSlots) {
        for i in slots.iter() {
            crate::nnue::simd::prefetch(self.corr.as_ptr().wrapping_add(i));
        }
    }

    fn correction(&self, slots: &CorrSlots) -> i32 {
        let sum: i32 = slots.iter().map(|i| self.corr[i]).sum();
        sum.clamp(-CORR_MAX, CORR_MAX) / CORR_GRAIN
    }

    /// Moves the correction toward (search score − raw eval), weighted by depth. All its
    /// entries take the same step, the error their sum leaves, so the difference is learned once.
    /// `raw` is the eval the node started with: the correction has moved on in its subtree since.
    fn update_corr(&mut self, slots: &CorrSlots, raw: i32, score: i32, depth: usize) {
        if score.abs() >= MATE_THRESHOLD {
            return;
        }
        let w = (depth as i32 + 1).min(16);
        let sum: i32 = slots.iter().map(|i| self.corr[i]).sum();
        let step = ((score - raw) * CORR_GRAIN - sum) * w / 256;
        for i in slots.iter() {
            self.corr[i] = (self.corr[i] + step).clamp(-CORR_MAX, CORR_MAX);
        }
    }

    /// Ordering key: TT/best move, good captures (SEE ≥ 0, by MVV-LVA), killers, quiet moves
    /// by history, then losing captures last.
    fn order_key(&self, board: &Board, m: Move, tt_move: Move, counter: Move, ply: usize) -> i32 {
        if m == tt_move {
            i32::MAX
        } else if m.is_capture() {
            let base = if see_ge(board, m, 0) { 1_000_000 } else { -1_000_000 };
            base + mvv_lva(board, m)
        } else {
            self.quiet_key(board, counter, ply)(m)
        }
    }
}

// Stages of `MovePicker`.
const PICK_TT: u8 = 0;
const PICK_GEN_CAPTURES: u8 = 1;
const PICK_CAPTURES: u8 = 2;
const PICK_GEN_QUIETS: u8 = 3;
const PICK_QUIETS: u8 = 4;
const PICK_BAD_CAPTURES: u8 = 5;
/// Moves `MovePicker::select` picks one by one before sorting the rest of a list.
const SELECT_THEN_SORT: usize = 3;

/// Staged move ordering for `alpha_beta`: the TT move, captures with SEE ≥ 0 by MVV-LVA, quiet
/// moves by `order_key` (killers, counter move, history), then the losing captures. With fixed
/// heuristics this is the order of sorting all legal moves by `order_key` (ties by the move),
/// but the quiet moves are generated and scored only once no capture has cut, SEE runs only
/// for the captures reached, and each move is selected instead of sorting the whole list.
struct MovePicker {
    stage: u8,
    /// Legal TT move, searched first (NULL if none).
    tt_move: Move,
    counter: Move,
    list: MoveList,
    /// Ordering key and move in one number, `key << 16 | move`: compares like (key, move).
    keys: [MaybeUninit<i64>; 256],
    next: usize,
    /// Moves selected from the current list; past `SELECT_THEN_SORT` the rest is sorted once.
    picked_here: usize,
    bad: MoveList,
    bad_next: usize,
    /// Moves handed out so far, plus the quiet ones `skip_quiets` dropped.
    picked: usize,
    skip: bool,
}

/// Quiet moves that late move and futility pruning may skip, unless they give check.
fn is_quiet(m: Move, killers: &[Move; 2]) -> bool {
    !m.is_capture() && m.promotion_piece().is_none() && !killers.contains(&m)
}

impl MovePicker {
    fn new(tt_move: Move, counter: Move) -> Self {
        Self {
            stage: PICK_TT,
            tt_move,
            counter,
            list: MoveList::new(),
            // Only `keys[..list.count]` is read, always after `score` wrote it.
            keys: [MaybeUninit::uninit(); 256],
            next: 0,
            picked_here: 0,
            bad: MoveList::new(),
            bad_next: 0,
            picked: 0,
            skip: false,
        }
    }

    /// Drops the TT move from the freshly generated list and scores the rest.
    fn score(&mut self, key: impl Fn(Move) -> i32) {
        let mut n = 0;
        let moves = self.list.as_mut_slice();
        for i in 0..moves.len() {
            let m = moves[i];
            if m != self.tt_move {
                moves[n] = m;
                self.keys[n].write((i64::from(key(m)) << 16) | i64::from(m.0));
                n += 1;
            }
        }
        self.list.truncate(n);
        self.next = 0;
        self.picked_here = 0;
    }

    /// The best remaining move of the list by (key, move). The first few are selected (a cut
    /// often comes early); once more are needed, the rest is sorted in one go (selecting every
    /// move would be quadratic at nodes that search them all).
    fn select(&mut self) -> Option<Move> {
        let (next, n) = (self.next, self.list.len());
        if next >= n {
            return None;
        }
        // SAFETY: `score` wrote keys[..n] for the current list.
        let keys = unsafe { std::slice::from_raw_parts_mut(self.keys.as_mut_ptr().cast::<i64>(), n) };
        if self.picked_here < SELECT_THEN_SORT {
            let (mut best, mut max) = (next, keys[next]);
            for (j, &key) in keys.iter().enumerate().skip(next + 1) {
                // No branch: which key is the largest so far is hard to predict.
                best = std::hint::select_unpredictable(key > max, j, best);
                max = max.max(key);
            }
            keys.swap(next, best);
        } else if self.picked_here == SELECT_THEN_SORT {
            keys[next..n].sort_unstable_by(|a, b| b.cmp(a));
        }
        self.picked_here += 1;
        self.next += 1;
        Some(Move(keys[next] as u16))
    }

    /// From here on only quiet moves that give check or are killers are handed out: the others
    /// left are dropped, or never scored if none was generated yet.
    fn skip_quiets(&mut self, board: &Board, killers: &[Move; 2]) {
        if self.skip {
            return;
        }
        self.skip = true;
        if self.stage != PICK_QUIETS {
            return;
        }
        let info = board.check_info();
        let keep = |m| !is_quiet(m, killers) || board.gives_check(&info, m);
        let (mut kept, len) = (self.next, self.list.len());
        for i in self.next..len {
            // SAFETY: `score` wrote keys[..len] for the current list.
            let key = unsafe { self.keys[i].assume_init() };
            if keep(Move(key as u16)) {
                self.keys[kept].write(key);
                kept += 1;
            }
        }
        self.list.truncate(kept);
        self.picked += len - kept;
    }

    fn next(&mut self, board: &Board, heur: &mut Heuristics, ply: usize) -> Option<Move> {
        let m = loop {
            match self.stage {
                PICK_TT => {
                    self.stage = PICK_GEN_CAPTURES;
                    if self.tt_move != Move::NULL {
                        break Some(self.tt_move);
                    }
                }
                PICK_GEN_CAPTURES => {
                    self.list.clear();
                    board.generate_captures(&mut self.list);
                    self.score(|m| mvv_lva(board, m));
                    self.stage = PICK_CAPTURES;
                }
                // Captures by MVV-LVA; a losing one (SEE < 0) waits until after the quiet moves.
                PICK_CAPTURES => match self.select() {
                    Some(m) if see_ge(board, m, 0) => break Some(m),
                    Some(m) => self.bad.push(m),
                    None => self.stage = PICK_GEN_QUIETS,
                },
                PICK_GEN_QUIETS => {
                    self.list.clear();
                    board.generate_quiet_moves(&mut self.list);
                    if self.skip {
                        let (info, killers) = (board.check_info(), heur.killers[ply]);
                        // The TT move is in the list too: `score` takes it out, it was counted before.
                        self.picked += self.list.retain(|m| m == self.tt_move || !is_quiet(m, &killers) || board.gives_check(&info, m));
                    }
                    if !self.list.is_empty() {
                        heur.find_threats(board, ply);
                    }
                    self.score(heur.quiet_key(board, self.counter, ply));
                    self.stage = PICK_QUIETS;
                }
                PICK_QUIETS => match self.select() {
                    Some(m) => break Some(m),
                    None => self.stage = PICK_BAD_CAPTURES,
                },
                // Already in order: they were set aside in MVV-LVA order.
                _ => {
                    let m = *self.bad.as_slice().get(self.bad_next)?;
                    self.bad_next += 1;
                    break Some(m);
                }
            }
        };
        self.picked += 1;
        m
    }
}

/// Recursively evaluates positions using alpha-beta pruning.
/// Zero heap allocations in recursion.
fn alpha_beta(
    board: &mut Board,
    mut depth: usize,
    ply: usize,
    mut alpha: i32,
    beta: i32,
    // Expected to fail high: a null-window child of a node expected to fail low, or a reduced move.
    cut_node: bool,
    ctx: &mut SearchContext,
) -> i32 {
    ctx.stats.nodes += 1;

    // Periodic time and node limit check (every 1024 nodes)
    if (ctx.stats.nodes & 1023) == 0 && should_stop(ctx) {
        return 0;
    }

    // Check extension: search one ply deeper when in check (also stops qsearch at depth 0
    // from standing pat in check).
    let in_check = board.is_in_check();
    if in_check {
        depth += 1;
    }

    // 50-move rule, a repetition (once inside the search path, threefold before the root) or
    // no mating material; checked before qsearch too. Inside qsearch only material is checked:
    // one side plays only captures there, so no position repeats, and a quiet evasion crossing
    // the 50-move limit is accepted as rare.
    // A checkmate given by the 100th half-move still counts as mate.
    if board.halfmove_clock >= 100 && in_check {
        let mut moves = MoveList::new();
        board.generate_legal_moves(&mut moves);
        if moves.is_empty() {
            return -MATE_SCORE + ply as i32;
        }
    }
    if board.halfmove_clock >= 100 || is_search_repetition(board, ctx.root_history) || insufficient_material(board) {
        return draw_score(ply, ctx);
    }

    if depth == 0 {
        return quiescence(board, ply, alpha, beta, ctx);
    }
    // Extensions can lengthen lines; the ply tables end at MAX_PLY.
    if ply >= MAX_PLY - 1 {
        return ctx.eval.evaluate(board);
    }

    if let Some(c) = ctx.heur.cut_count.get_mut(ply + 2) {
        *c = 0;
    }

    let key = board.zobrist_hash();
    let excluded = ctx.heur.excluded[ply];
    let mut tt_move = Move::NULL;
    let tt_entry = ctx.tt.probe(key, ply);
    if let Some(e) = tt_entry {
        tt_move = e.mv;
        let score = e.score as i32;
        // Cut only at null-window nodes so the PV keeps coming from real search, and not near
        // the 50-move rule, where the stored score may ignore a draw that is now close.
        // A singular search (excluded move) must search the remaining moves for real.
        if beta - alpha == 1
            && excluded == Move::NULL
            && board.halfmove_clock < 90
            && e.depth as usize >= depth
            && match e.bound {
                Bound::Exact => true,
                Bound::Lower => score >= beta,
                Bound::Upper => score <= alpha,
            }
        {
            // A quiet move that cuts from the TT earns history as if it had been searched.
            if score >= beta && e.mv != Move::NULL && !e.mv.is_capture() && !e.mv.is_promotion() {
                ctx.heur.threats_at[ply] = board.attacks_of(!board.side_to_move).0;
                ctx.heur.update(board.side_to_move.index(), ply, e.mv, &[e.mv], depth);
                ctx.heur.update_cont(board, ply, e.mv, &[e.mv], depth);
            }
            return score;
        }
    }

    // Small ProbCut: a TT score 300 above beta from a search at most four plies shallower. This one would hardly
    // end below beta. Before the net is asked and before a null move is searched for the same answer.
    if beta - alpha == 1 && excluded == Move::NULL && board.halfmove_clock < 90 && beta.abs() < MATE_THRESHOLD {
        let high = beta + 300;
        if tt_entry.is_some_and(|e| e.bound != Bound::Upper && e.depth as usize + 4 >= depth && (high..MATE_THRESHOLD).contains(&(e.score as i32))) {
            return high;
        }
    }

    // Internal iterative reduction: without a TT move this node was never searched (or its
    // move was useless), so search it one ply shallower. Not in a singular search.
    if tt_move == Move::NULL && excluded == Move::NULL && depth >= tp::IIR_DEPTH() as usize {
        depth -= 1;
    }

    let prunable = beta - alpha == 1 && ply > 0 && !in_check;
    // In the PV now or in an earlier search: such nodes are pruned and reduced less.
    let tt_pv = beta - alpha > 1 || tt_entry.is_some_and(|e| e.pv);
    // Computed once: neither the position nor the moves before it change until the update below. The
    // entries load while the net is at work.
    let corr = if in_check { CorrSlots::default() } else { ctx.heur.corr_slots(board, ply) };
    ctx.heur.prefetch_slots(&corr);
    if prunable && depth >= 3 {
        ctx.tt.prefetch(key ^ crate::board::zobrist::side_key()); // the null move's
    }
    let raw_eval = if in_check { None } else { Some(raw_eval(board, tt_entry, ctx)) };
    let static_eval = raw_eval.map_or(NO_EVAL, |e| e + ctx.heur.correction(&corr));
    ctx.heur.eval_at[ply] = static_eval;
    // "Improving": static eval is higher than at our previous turn (two plies back, or four
    // if we were in check then). Positions getting worse are pruned and reduced more.
    let improving = !in_check
        && [2, 4]
            .iter()
            .filter_map(|&b| ply.checked_sub(b).map(|p| ctx.heur.eval_at[p]))
            .find(|&e| e != NO_EVAL)
            .is_none_or(|e| static_eval > e);

    // Reverse futility pruning: near the leaves, a static eval far above beta holds. Not in a singular search:
    // the eval belongs to the position with the excluded move, so it says nothing about the other moves.
    if prunable && !tt_pv && excluded == Move::NULL && depth <= tp::RFP_DEPTH() as usize && beta.abs() < MATE_THRESHOLD && static_eval - tp::RFP_MARGIN() * (depth as i32 - improving as i32) >= beta {
        return static_eval;
    }

    // Razoring: far below alpha near the leaves only captures can help; quiescence checks that.
    if prunable && depth <= 3 && excluded == Move::NULL && alpha.abs() < MATE_THRESHOLD && static_eval + 450 + 250 * (depth as i32) < alpha {
        let score = quiescence(board, ply, alpha, beta, ctx);
        if score <= alpha || ctx.stop_flag.load(Ordering::Relaxed) {
            return score;
        }
    }

    // Null move pruning: if passing still fails high, a real move will too. Not in PV nodes,
    // in check, twice in a row, or without pieces (pawn endgames are prone to zugzwang).
    if prunable
        && depth >= 3
        && excluded == Move::NULL
        && !ctx.heur.null_at[ply - 1]
        && has_non_pawn_material(board)
        && static_eval >= beta
        && tt_entry.is_none_or(|e| e.bound != Bound::Upper || e.score as i32 >= beta)
        && beta > -MATE_THRESHOLD
    {
        // One ply more for every 200 cp above beta, at most three.
        let r = 3 + depth / tp::NMP_DIV() as usize + ((static_eval - beta) / 200).min(3) as usize;
        board.make_null_move();
        ctx.heur.null_at[ply] = true;
        ctx.heur.record(board, ply, Move::NULL);
        let score = -alpha_beta(board, depth.saturating_sub(1 + r), ply + 1, -beta, -beta + 1, !cut_node, ctx);
        ctx.heur.null_at[ply] = false;
        board.unmake_null_move();
        if ctx.stop_flag.load(Ordering::Relaxed) {
            return 0;
        }
        if score >= beta {
            return if score >= MATE_THRESHOLD { beta } else { score };
        }
    }

    // A legal TT move is searched before the other moves are generated: it often cuts at once.
    let tt_first = tt_move != Move::NULL && board.is_legal(tt_move);
    let counter = ctx.heur.counter_slot(board, ply).map_or(Move::NULL, |c| *c);
    let mut picker = MovePicker::new(if tt_first { tt_move } else { Move::NULL }, counter);

    ctx.heur.threats_at[ply] = 0;
    let mut best_move = Move::NULL;
    let mut best_score = -MATE_SCORE;
    let pv_node = beta - alpha > 1;
    let mut tried_quiets = [Move::NULL; 64];
    let mut quiets_tried = 0;
    loop {
        // At shallow null-window nodes quiet moves that do not give check are skipped by
        // late move pruning: after the first 3 + depth² / 4, or 3 + depth² when improving;
        // futility pruning: when the static eval is so far below alpha that they cannot catch up.
        // Once one of the two applies, it applies to every quiet move still to come.
        if prunable && alpha > -MATE_THRESHOLD {
            let n = picker.picked;
            let late = depth <= tp::LMP_DEPTH() as usize && n >= tp::LMP_BASE() as usize + depth * depth / if improving { 1 } else { 4 };
            let futile = depth <= tp::FUT_DEPTH() as usize
                && n > 0
                && static_eval + tp::FUT_MARGIN() * depth as i32 + if improving { tp::FUT_IMPROVING() } else { tp::FUT_OTHER() } <= alpha;
            if late || futile {
                picker.skip_quiets(board, &ctx.heur.killers[ply]);
            }
        }
        let Some(m) = picker.next(board, ctx.heur, ply) else { break };
        // Index of the move in the ordered list (pruned and excluded moves count too).
        let i = picker.picked - 1;
        if m == excluded {
            continue;
        }
        // Singular extension: if every other move fails clearly below the TT score in a
        // shallow search without the TT move, the TT move is the only good one; search it deeper.
        let mut extension = 0i32;
        if let Some(e) = tt_entry.filter(|_| m == tt_move && ply > 0 && excluded == Move::NULL) {
            let tt_score = e.score as i32;
            if depth >= tp::SE_DEPTH() as usize
                && ply < 2 * ctx.root_depth
                && e.depth as usize + 3 >= depth
                && e.bound != Bound::Upper
                && tt_score.abs() < MATE_THRESHOLD
            {
                let singular_beta = tt_score - tp::SE_MARGIN() * depth as i32;
                ctx.heur.excluded[ply] = m;
                let v = alpha_beta(board, (depth - 1) / 3, ply, singular_beta - 1, singular_beta, cut_node, ctx);
                ctx.heur.excluded[ply] = Move::NULL;
                if ctx.stop_flag.load(Ordering::Relaxed) {
                    return 0;
                }
                if v < singular_beta {
                    // Two plies when the others are far worse.
                    extension = 1 + (!pv_node && v < singular_beta - 40 && ply < ctx.root_depth) as i32;
                } else if singular_beta >= beta {
                    // Multicut: another move also beats beta without the TT move, so this
                    // node fails high on at least two moves; cut without searching the TT move.
                    return singular_beta;
                } else if tt_score >= beta || cut_node {
                    // Not singular, but likely to fail high anyway: one ply less, two when the TT score says so.
                    extension = -1 - (tt_score >= beta && !pv_node) as i32;
                }
            }
        }
        let quiet = is_quiet(m, &ctx.heur.killers[ply]);
        // SEE pruning: at shallow null-window nodes skip moves that lose too much material.
        if prunable && i > 0 && depth <= tp::SEE_DEPTH() as usize && alpha > -MATE_THRESHOLD {
            let margin = if m.is_capture() { tp::SEE_CAPTURE() } else { tp::SEE_QUIET() } * depth as i32;
            if !see_ge(board, m, margin) {
                continue;
            }
        }
        let child = board.key_after(m);
        ctx.tt.prefetch(child);
        ctx.eval.prefetch(child);
        let hangs = depth >= 3 && i >= 3 && quiet && !in_check && !see_ge(board, m, 0);
        ctx.heur.record(board, ply, m);
        ctx.heur.prefetch_corr(ply);
        let undo = ctx.eval.make_move(board, m);
        // Late move reductions: quiet, non-checking moves late in the list get a shallower
        // null-window search (log formula, one ply less at PV nodes, one more at cut nodes).
        let mut reduction = 0;
        if depth >= 3 && i >= 3 && quiet && !in_check && !board.is_in_check() {
            // One ply more also when many replies to this node's moves have failed high, and when the move loses
            // material; one less in or near the PV and where the correction history changes the eval a lot.
            let corrected = raw_eval.is_some_and(|raw| (static_eval - raw).abs() > 50);
            reduction = (lmr::reduction(depth, i) + !improving as usize + cut_node as usize + (ctx.heur.cut_count[ply + 1] > 3) as usize + hangs as usize)
                .saturating_sub(tt_pv as usize + corrected as usize)
                .min(depth - 2);
        } else if depth >= 3 && i >= 3 && picker.stage == PICK_BAD_CAPTURES && !in_check && !board.is_in_check() {
            // Captures that lose material come last: one ply less.
            reduction = 1;
        }
        let score = pvs_child(board, (depth as i32 - 1 + extension) as usize, ply + 1, alpha, beta, (i > 0).then_some(reduction), cut_node, ctx);
        ctx.eval.unmake_move(board, m, &undo);

        if ctx.stop_flag.load(Ordering::Relaxed) {
            return 0;
        }

        if !m.is_capture() && quiets_tried < tried_quiets.len() {
            tried_quiets[quiets_tried] = m;
            quiets_tried += 1;
        }
        if score >= beta {
            ctx.heur.cut_count[ply] += 1;
            if !m.is_capture() {
                ctx.heur.find_threats(board, ply);
                // A clear cutoff counts as one ply deeper.
                let depth = depth + (score > beta + 60) as usize;
                ctx.heur.update(board.side_to_move.index(), ply, m, &tried_quiets[..quiets_tried], depth);
                if let Some(c) = ctx.heur.counter_slot(board, ply) {
                    *c = m;
                }
                ctx.heur.update_cont(board, ply, m, &tried_quiets[..quiets_tried], depth);
            }
            if excluded == Move::NULL {
                if !in_check && !m.is_capture() && score > static_eval {
                    ctx.heur.update_corr(&corr, raw_eval.expect("not in check"), score, depth);
                }
                store_unless_near_50(ctx, board, key, m, score, depth as i32, Bound::Lower, ply, raw_eval, tt_pv);
            }
            return score;
        }
        best_score = best_score.max(score);
        if score > alpha {
            alpha = score;
            best_move = m;
        }
    }
    if picker.picked == 0 {
        return if in_check { -MATE_SCORE + ply as i32 } else { draw_score(ply, ctx) }; // mate or stalemate
    }
    // Every move pruned: fall back to the fail-hard bound.
    if best_score == -MATE_SCORE {
        best_score = alpha;
    }

    // A singular search saw only part of the moves: its result must not reach the TT.
    if excluded != Move::NULL {
        return best_score;
    }
    let bound = if best_move == Move::NULL { Bound::Upper } else { Bound::Exact };
    let quiet_best = best_move == Move::NULL || !best_move.is_capture();
    if best_move != Move::NULL && quiet_best {
        // The best move of a PV node teaches the histories like one that cut.
        ctx.heur.find_threats(board, ply);
        ctx.heur.update(board.side_to_move.index(), ply, best_move, &tried_quiets[..quiets_tried], depth);
        ctx.heur.update_cont(board, ply, best_move, &tried_quiets[..quiets_tried], depth);
    }
    if !in_check && quiet_best && (bound == Bound::Exact || best_score < static_eval) {
        ctx.heur.update_corr(&corr, raw_eval.expect("not in check"), best_score, depth);
    }
    store_unless_near_50(ctx, board, key, best_move, best_score, depth as i32, bound, ply, raw_eval, tt_pv);
    best_score
}

/// Principal variation search for one child (already made on `board`), from the parent's view:
/// the first move gets the full window, later moves a null window that is re-searched
/// only if it beats alpha.
#[allow(clippy::too_many_arguments)] // all of it is per-call search state
fn pvs_child(
    board: &mut Board,
    depth: usize,
    ply: usize,
    alpha: i32,
    beta: i32,
    // None: first move, full window. Some(r): later move, null window reduced by r plies.
    late: Option<usize>,
    // The parent's cut-node flag.
    cut_node: bool,
    ctx: &mut SearchContext,
) -> i32 {
    let Some(reduction) = late else {
        return -alpha_beta(board, depth, ply, -beta, -alpha, beta - alpha == 1 && !cut_node, ctx);
    };
    let mut score = -alpha_beta(board, depth - reduction, ply, -alpha - 1, -alpha, reduction > 0 || !cut_node, ctx);
    // After a stop the score is meaningless: no re-search (the caller discards it).
    let stopped = |ctx: &SearchContext| ctx.stop_flag.load(Ordering::Relaxed);
    // A reduced move that beats alpha is re-searched at full depth first.
    if score > alpha && reduction > 0 && !stopped(ctx) {
        score = -alpha_beta(board, depth, ply, -alpha - 1, -alpha, !cut_node, ctx);
    }
    if score > alpha && score < beta && !stopped(ctx) {
        -alpha_beta(board, depth, ply, -beta, -alpha, false, ctx)
    } else {
        score
    }
}

/// No side can mate: kings only, or kings plus a single minor piece.
pub(crate) fn insufficient_material(board: &Board) -> bool {
    let heavy = board.pieces[PieceType::Pawn.index()]
        | board.pieces[PieceType::Rook.index()]
        | board.pieces[PieceType::Queen.index()];
    let minors = board.pieces[PieceType::Knight.index()] | board.pieces[PieceType::Bishop.index()];
    heavy.is_empty() && minors.count() <= 1
}

fn has_non_pawn_material(board: &Board) -> bool {
    let ours = board.colors[board.side_to_move.index()];
    let pawns_kings = board.pieces[PieceType::Pawn.index()] | board.pieces[PieceType::King.index()];
    (ours & !pawns_kings).is_not_empty()
}

/// Stores in the TT unless the 50-move rule is near: a score shaped by an upcoming draw would
/// be reused for the same position with a fresh clock (probes are already skipped there).
#[allow(clippy::too_many_arguments)] // the TT entry's fields plus the board and context
fn store_unless_near_50(ctx: &mut SearchContext, board: &Board, key: u64, m: Move, score: i32, depth: i32, bound: Bound, ply: usize, eval: Option<i32>, pv: bool) {
    if board.halfmove_clock < 90 {
        ctx.tt.store(key, m, score, depth, bound, ply, eval, pv);
    }
}

/// Static eval without the correction history: from the TT entry of this position if it holds one.
#[inline(always)]
fn raw_eval(board: &Board, entry: Option<TtEntry>, ctx: &mut SearchContext) -> i32 {
    entry.and_then(|e| e.eval).unwrap_or_else(|| ctx.eval.evaluate(board))
}

/// Score of a draw for the side to move at `ply`: the root side (even plies) gets −contempt.
fn draw_score(ply: usize, ctx: &SearchContext) -> i32 {
    // Draws differ by a centipawn either way, so that the search does not settle on the first one.
    let noise = (ctx.stats.nodes & 2) as i32 - 1;
    noise + if ply.is_multiple_of(2) { -ctx.limits.contempt } else { ctx.limits.contempt }
}

/// Draw by repetition for the search: any earlier occurrence of this position on the search
/// path (history index >= `root_history`) counts, game positions before the root need two.
fn is_search_repetition(board: &Board, root_history: usize) -> bool {
    let h = &board.history;
    let key = board.zobrist_hash();
    let limit = h.len().saturating_sub(board.halfmove_clock as usize);
    let mut before_root = 0;
    for i in (limit..h.len()).rev().skip(1).step_by(2) {
        if h[i].zobrist_hash == key {
            if i >= root_history {
                return true;
            }
            before_root += 1;
            if before_root >= 2 {
                return true;
            }
        }
    }
    false
}

/// MVV-LVA key: most valuable victim first, then least valuable attacker.
fn mvv_lva(board: &Board, m: Move) -> i32 {
    let victim = if m.is_en_passant() {
        PieceType::Pawn
    } else {
        board.piece_at(m.to_sq()).map_or(PieceType::Pawn, |p| p.piece_type)
    };
    let attacker = board.piece_at(m.from_sq()).map_or(PieceType::Pawn, |p| p.piece_type);
    piece_value(victim) * 8 - attacker.index() as i32
}

/// Captures-only search at the horizon so the score does not depend on who made the
/// last capture (otherwise odd and even depths flip between winning and losing material).
/// In check there is no stand pat: every evasion is searched, and no evasion is mate.
fn quiescence(board: &mut Board, ply: usize, mut alpha: i32, beta: i32, ctx: &mut SearchContext) -> i32 {
    ctx.stats.nodes += 1;
    if (ctx.stats.nodes & 1023) == 0 && should_stop(ctx) {
        return 0;
    }
    let in_check = board.is_in_check();
    if ply >= MAX_PLY - 1 {
        return if in_check { 0 } else { ctx.eval.evaluate(board) + ctx.heur.correction(&ctx.heur.corr_slots(board, ply)) };
    }
    // Captures can leave no mating material.
    if insufficient_material(board) {
        return draw_score(ply, ctx);
    }

    // TT: any stored bound cuts at null-window nodes (qsearch is depth 0, every entry is deep enough).
    let key = board.zobrist_hash();
    let tt_entry = ctx.tt.probe(key, ply);
    let tt_move = match tt_entry {
        Some(e) => {
            let score = e.score as i32;
            if beta - alpha == 1
                && board.halfmove_clock < 90
                && match e.bound {
                    Bound::Exact => true,
                    Bound::Lower => score >= beta,
                    Bound::Upper => score <= alpha,
                }
            {
                return score;
            }
            e.mv
        }
        None => Move::NULL,
    };
    let alpha_orig = alpha;
    let mut best_move = Move::NULL;

    let mut best_score = -MATE_SCORE + ply as i32;
    let mut equal_trade = i32::MAX; // what a capture that wins nothing might still reach
    let tt_pv = beta - alpha > 1 || tt_entry.is_some_and(|e| e.pv);
    let corr = if in_check { CorrSlots::default() } else { ctx.heur.corr_slots(board, ply) };
    ctx.heur.prefetch_slots(&corr);
    let raw_eval = if in_check { None } else { Some(raw_eval(board, tt_entry, ctx)) };
    if let Some(raw) = raw_eval {
        let stand_pat = raw + ctx.heur.correction(&corr);
        if stand_pat >= beta {
            return beta + (stand_pat - beta) / 2; // the eval alone does not prove its full lead
        }
        equal_trade = stand_pat + 250;
        alpha = alpha.max(stand_pat);
        best_score = stand_pat;
    }

    // Out of check only the noisy moves are searched: generate just those.
    let mut moves = MoveList::new();
    if in_check {
        board.generate_legal_moves(&mut moves);
    } else {
        board.generate_noisy_moves(&mut moves);
        // Stalemate (mate is the -MATE_SCORE best score above, with no evasion to raise it):
        // only possible without noisy moves and without a king move; then check every move.
        if moves.is_empty() && !board.king_has_quiet_move() {
            let mut all = MoveList::new();
            board.generate_legal_moves(&mut all);
            if all.is_empty() {
                return draw_score(ply, ctx);
            }
        }
    }
    // Noisy moves: captures and queen or knight promotions (a knight can mate or fork where a
    // queen stalemates); in check, every evasion.
    let noisy = |m: &Move| m.is_capture() || matches!(m.promotion_piece(), Some(PieceType::Queen | PieceType::Knight));
    let order = |m: &Move| match () {
        _ if *m == tt_move && noisy(m) => i32::MAX,
        _ if noisy(m) => mvv_lva(board, *m) + if m.is_capture() { 0 } else { 1000 },
        _ => i32::MIN,
    };
    let list = moves.as_mut_slice();
    // Ties broken by the move itself, so the order never depends on what else the list holds.
    list.sort_unstable_by_key(|m| std::cmp::Reverse((order(m), m.0)));

    for &m in list.iter() {
        // Quiet evasions come last: once a move avoids mate, they are skipped.
        if !noisy(&m) && (!in_check || best_score > -MATE_THRESHOLD) {
            break;
        }
        // Moves that lose material cannot raise a stand-pat score.
        if !in_check && !see_ge(board, m, 0) {
            continue;
        }
        // Captures that win nothing are not worth a look that far below alpha.
        if equal_trade <= alpha && !m.is_promotion() && !see_ge(board, m, 1) {
            best_score = best_score.max(equal_trade);
            continue;
        }
        let child = board.key_after(m);
        ctx.tt.prefetch(child);
        ctx.eval.prefetch(child);
        ctx.heur.record(board, ply, m); // for the correction history
        ctx.heur.prefetch_corr(ply);
        let undo = ctx.eval.make_move(board, m);
        let score = -quiescence(board, ply + 1, -beta, -alpha, ctx);
        ctx.eval.unmake_move(board, m, &undo);

        if ctx.stop_flag.load(Ordering::Relaxed) {
            return 0;
        }
        if score >= beta {
            store_unless_near_50(ctx, board, key, m, score, 0, Bound::Lower, ply, raw_eval, tt_pv);
            return score;
        }
        if score > best_score {
            best_score = score;
            best_move = m;
        }
        alpha = alpha.max(score);
    }
    let bound = if best_score > alpha_orig { Bound::Exact } else { Bound::Upper };
    store_unless_near_50(ctx, board, key, best_move, best_score, 0, bound, ply, raw_eval, tt_pv);
    best_score
}

/// Time/node limit check shared by the main search and quiescence; sets the stop flag.
fn should_stop(ctx: &SearchContext) -> bool {
    ctx.stats.shared[ctx.stats.id].store(ctx.stats.nodes, Ordering::Relaxed);
    let out_of_time = ctx
        .limits
        .time_limits
        .hard_limit
        .is_some_and(|hard| time_used(ctx.limits, ctx.stats.start_time).is_some_and(|t| t >= hard));
    let out_of_nodes = ctx.limits.nodes.is_some_and(|max| ctx.stats.total() >= max);
    if out_of_time || out_of_nodes {
        ctx.stop_flag.store(true, Ordering::Relaxed);
    }
    ctx.stop_flag.load(Ordering::Relaxed)
}

/// Executes synchronous search with iterative deepening.
/// Emits search progress via `info_callback` if provided.
/// Runs `search` with a fresh 16 MB transposition table (bench, tests).
pub fn search_sync(
    board: &mut Board,
    limits: &SearchLimits,
    stop_flag: &AtomicBool,
    info_callback: Option<&dyn Fn(&SearchInfo)>,
) -> SearchResult {
    search(board, limits, stop_flag, info_callback, &mut TranspositionTable::new(16))
}

/// The best move followed by the TT moves after it: legal moves only, at most `depth`, and none
/// past a draw (GUIs warn about those).
fn pv_line(board: &Board, best: Move, depth: usize, tt: &TranspositionTable) -> Vec<Move> {
    let mut b = board.clone();
    let mut pv = vec![best];
    b.make_move(best);
    while pv.len() < depth && b.halfmove_clock < 100 && !b.is_repetition() && !insufficient_material(&b) {
        let Some(m) = tt.probe(b.zobrist_hash, 0).map(|e| e.mv).filter(|&m| m != Move::NULL) else { break };
        let mut moves = MoveList::new();
        b.generate_legal_moves(&mut moves);
        if !moves.as_slice().contains(&m) {
            break;
        }
        b.make_move(m);
        pv.push(m);
    }
    pv
}

fn report(info_callback: Option<&dyn Fn(&SearchInfo)>, depth: usize, score: i32, best: Move, stats: &SearchStats, board: &Board, tt: &TranspositionTable) {
    if let Some(callback) = info_callback {
        let elapsed = stats.start_time.elapsed();
        callback(&SearchInfo {
            depth,
            score_str: format_score(score),
            nodes: stats.total(),
            nps: calculate_nps(stats.total(), elapsed),
            time_ms: elapsed.as_millis() as u64,
            hashfull: tt.hashfull(),
            pv: pv_line(board, best, depth, tt),
        });
    }
}

/// Search with `limits.threads` threads; `tt` persists between calls (UCI keeps it across moves).
/// All threads run the same iterative deepening and share only the TT, so each profits from what
/// the others found (Lazy SMP). The first one, on the caller's thread, keeps the limits and answers.
pub fn search(
    board: &mut Board,
    limits: &SearchLimits,
    stop_flag: &AtomicBool,
    info_callback: Option<&dyn Fn(&SearchInfo)>,
    tt: &mut TranspositionTable,
) -> SearchResult {
    tt.new_search();
    let start_time = Instant::now();
    let mut root_moves = MoveList::new();
    board.generate_legal_moves(&mut root_moves);

    // If no legal moves, return immediately
    if root_moves.is_empty() {
        let score = if board.is_in_check() {
            -MATE_SCORE
        } else {
            0
        };

        // If infinite or still pondering, wait for stop before returning
        while must_wait(limits) && !stop_flag.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        tt.heur.iter_mut().for_each(|h| h.age());
        return SearchResult {
            best_move: Move::NULL,
            ponder_move: Move::NULL,
            score,
            depth: 0,
            nodes: 1,
        };
    }

    // Filter root moves by searchmoves if requested
    let candidate_moves: Vec<Move> = if let Some(ref allowed) = limits.searchmoves {
        let filtered: Vec<Move> = root_moves
            .as_slice()
            .iter()
            .copied()
            .filter(|m| allowed.contains(m))
            .collect();
        if filtered.is_empty() {
            root_moves.as_slice().to_vec()
        } else {
            filtered
        }
    } else {
        root_moves.as_slice().to_vec()
    };

    // Tables persist in the TT's slot across `go` within a game (ucinewgame clears them).
    let mut heur = std::mem::take(&mut tt.heur);
    heur.iter_mut().for_each(|h| h.age());
    heur.resize_with(limits.threads.max(1), Heuristics::new);
    let shared: Vec<AtomicU64> = heur.iter().map(|_| AtomicU64::new(0)).collect();
    let stats = |id| SearchStats { nodes: 0, start_time, shared: &shared, id };

    let (main_heur, helper_heur) = heur.split_first_mut().unwrap();
    let (stop_helpers, helper_tt) = (AtomicBool::new(false), &*tt);
    // Helpers search until the main thread is done, or all threads together reach the node limit.
    let helper_limits = SearchLimits { infinite: true, nodes: limits.nodes, contempt: limits.contempt, ..Default::default() };
    let result = std::thread::scope(|s| {
        for (i, h) in helper_heur.iter_mut().enumerate() {
            let (mut board, moves, stats) = (board.clone(), candidate_moves.clone(), stats(i + 1));
            let (limits, stop) = (&helper_limits, &stop_helpers);
            s.spawn(move || iterate(&mut board, limits, stop, None, helper_tt, h, moves, stats));
        }
        let result = iterate(board, limits, stop_flag, info_callback, helper_tt, main_heur, candidate_moves, stats(0));
        stop_helpers.store(true, Ordering::Relaxed);
        result
    });
    tt.heur = heur;
    result
}

/// Iterative deepening of one thread over `candidate_moves`.
#[allow(clippy::too_many_arguments)] // what the threads share, and what each has of its own
fn iterate(
    board: &mut Board,
    limits: &SearchLimits,
    stop_flag: &AtomicBool,
    info_callback: Option<&dyn Fn(&SearchInfo)>,
    tt: &TranspositionTable,
    heur: &mut Heuristics,
    mut candidate_moves: Vec<Move>,
    mut stats: SearchStats,
) -> SearchResult {
    let mut evaluator = Evaluator::new(board);
    let root_history = board.history.len();
    let mut best_move = candidate_moves[0];
    let mut best_score = -MATE_SCORE;
    let mut completed_depth = 0;
    let mut stable = 0usize;
    // Nodes this thread spent on each root move, [from · 64 + to].
    let mut root_nodes = vec![0u64; 4096];
    // Scores of the finished iterations.
    let mut scores = Vec::new();
    let slot = |m: Move| m.from_sq() as usize * 64 + m.to_sq() as usize;

    let max_depth = limits.depth.unwrap_or(64);

    for current_depth in 1..=max_depth {
        // Aspiration window around the last score from depth 4; it widens by half on each
        // fail, and a fail-high is re-searched one ply shallower (at most two plies).
        let mut delta = tp::ASP_DELTA();
        let (mut alpha_w, mut beta_w) = if current_depth >= 4 {
            ((best_score - delta).max(-32000), (best_score + delta).min(32000))
        } else {
            (-32000, 32000)
        };
        let mut fail_highs = 0;
        // The last move that failed high in this iteration: better than last iteration's best,
        // so it is kept if time runs out during its re-search.
        let mut fail_high: Option<(Move, i32)> = None;

        // Order root moves: place current best_move first, then captures
        candidate_moves.sort_by_key(|&m| std::cmp::Reverse(heur.order_key(board, m, best_move, Move::NULL, 0)));

        let mut ctx = SearchContext {
            stop_flag,
            limits,
            stats: &mut stats,
            tt,
            heur: &mut *heur,
            eval: &mut evaluator,
            root_history,
            root_depth: current_depth,
        };

        // `usable`: the window attempt searched its first move fully without failing low, so
        // its best move is at least as good as last iteration's (which is searched first).
        let (depth_best_move, depth_best_score, usable) = loop {
            let search_depth = current_depth.saturating_sub(fail_highs).max(1);
            let mut alpha = alpha_w;
            let mut depth_best_move = candidate_moves[0];
            let mut depth_best_score = -32000;

            // Children only write eval_at from ply 1 on, so the root's entry is set once.
            ctx.heur.eval_at[0] = if board.is_in_check() { NO_EVAL } else { ctx.eval.evaluate(board) + ctx.heur.correction(&ctx.heur.corr_slots(board, 0)) };
            ctx.heur.threats_at[0] = board.attacks_of(!board.side_to_move).0;
            for (i, &m) in candidate_moves.iter().enumerate() {
                ctx.heur.record(board, 0, m);
                let undo = ctx.eval.make_move(board, m);
                let before = ctx.stats.nodes;
                let score = pvs_child(board, search_depth - 1, 1, alpha, beta_w, (i > 0).then_some(0), false, &mut ctx);
                ctx.eval.unmake_move(board, m, &undo);
                root_nodes[slot(m)] += ctx.stats.nodes - before;

                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }

                if score > depth_best_score {
                    depth_best_score = score;
                    depth_best_move = m;
                }

                if score > alpha {
                    alpha = score;
                }
                if score >= beta_w {
                    break;
                }
            }

            if stop_flag.load(Ordering::Relaxed) {
                break (depth_best_move, depth_best_score, depth_best_score > alpha_w);
            }
            if depth_best_score <= alpha_w && alpha_w > -32000 {
                beta_w = (alpha_w + beta_w) / 2;
                alpha_w = (depth_best_score - delta).max(-32000);
                fail_highs = 0;
                fail_high = None;
            } else if depth_best_score >= beta_w && beta_w < 32000 {
                fail_high = Some((depth_best_move, depth_best_score));
                beta_w = (depth_best_score + delta).min(32000);
                fail_highs = (fail_highs + 1).min(2);
                // Search the move that failed high first next time.
                let pos = candidate_moves.iter().position(|&m| m == depth_best_move).unwrap();
                candidate_moves[..=pos].rotate_right(1);
            } else {
                break (depth_best_move, depth_best_score, true);
            }
            delta += delta / 2;
        };

        if stop_flag.load(Ordering::Relaxed) {
            // Keep a move from the aborted iteration once it beat the window.
            let kept = if usable && depth_best_score > -32000 { Some((depth_best_move, depth_best_score)) } else { fail_high };
            if let Some((m, score)) = kept {
                best_move = m;
                best_score = score;
                // The GUI expects bestmove to start the last reported PV.
                report(info_callback, current_depth, best_score, best_move, &stats, board, tt);
            }
            break;
        }

        stable = if current_depth > 1 && depth_best_move == best_move { (stable + 1).min(4) } else { 0 };
        best_move = depth_best_move;
        best_score = depth_best_score;
        completed_depth = current_depth;
        scores.push(best_score);

        report(info_callback, current_depth, best_score, best_move, &stats, board, tt);

        // Check node limit
        if let Some(max_nodes) = limits.nodes {
            if stats.total() >= max_nodes {
                break;
            }
        }
        if limits.soft_nodes.is_some_and(|soft| stats.total() >= soft) {
            break;
        }

        // Soft time limit: start another iteration until it is used up; the hard limit stops
        // an iteration that runs long, and its best move so far is kept (see above).
        if let Some(soft) = limits.time_limits.soft_limit {
            // Only one legal move: nothing to think about once a move is known.
            if candidate_moves.len() == 1 {
                break;
            }
            // Less time for a best move that has held for some iterations or took most of the
            // nodes, more when the other moves took them (200 % at a share of 0, 50 % at 100).
            let soft = if current_depth >= 6 {
                let share = (100 * root_nodes[slot(best_move)] / stats.nodes.max(1)).min(100) as u32;
                let falling = falling_pct(best_score, heur.last_score, scores.iter().rev().nth(3).copied());
                soft * STABILITY_PCT[stable] / 100 * (200 - 3 * share / 2) / 100 * falling / 100
            } else {
                soft
            };
            let soft = limits.time_limits.hard_limit.map_or(soft, |hard| soft.min(hard));
            if time_used(limits, stats.start_time).is_some_and(|t| t >= soft) {
                break;
            }
        }
    }

    heur.last_score = Some(best_score);

    // On infinite, or while still pondering, wait until stop_flag is signaled before finishing
    while must_wait(limits) && !stop_flag.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    SearchResult {
        best_move,
        ponder_move: tt_reply(board, best_move, tt),
        score: best_score,
        depth: completed_depth,
        nodes: stats.total(),
    }
}

/// The TT move of the position after `best`, if it is legal there.
fn tt_reply(board: &mut Board, best: Move, tt: &TranspositionTable) -> Move {
    if best == Move::NULL {
        return Move::NULL;
    }
    let undo = board.make_move(best);
    let reply = tt.probe(board.zobrist_hash, 0).map_or(Move::NULL, |e| e.mv);
    let mut moves = MoveList::new();
    board.generate_legal_moves(&mut moves);
    let legal = reply != Move::NULL && moves.as_slice().contains(&reply);
    board.unmake_move(best, &undo);
    if legal { reply } else { Move::NULL }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falling_scores_get_more_time() {
        assert_eq!(falling_pct(30, None, None), 100);
        assert_eq!(falling_pct(0, Some(30), Some(15)), 130);
        assert_eq!(falling_pct(30, Some(15), Some(30)), 90);
        assert_eq!([falling_pct(-MATE_SCORE, Some(0), None), falling_pct(MATE_SCORE, Some(0), Some(0))], [170, 70]);
    }

    /// With fixed heuristics the staged picker yields exactly the legal moves sorted by
    /// `order_key` (TT move first, ties by the move), each once: random positions, random
    /// history, continuation history, killers, counter and TT moves.
    #[test]
    fn move_picker_matches_full_sort() {
        use crate::board::zobrist::SplitMix64;
        let starts = [
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
            "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
        ];
        let mut rng = SplitMix64::new(0x9C4E_D5EE);
        let mut heur = Heuristics::new();
        let ply = 2;
        let mut checked = 0;
        while checked < 20_000 {
            let mut board = Board::from_fen(starts[(rng.next_u64() % starts.len() as u64) as usize]).unwrap();
            for _ in 0..150 {
                let mut all = MoveList::new();
                board.generate_legal_moves(&mut all);
                if all.is_empty() {
                    break;
                }
                let pick = |rng: &mut SplitMix64, n: usize| all.as_slice()[(rng.next_u64() % n as u64) as usize];
                for h in heur.history.iter_mut().flatten().flatten().flatten() {
                    *h = ((rng.next_u64() % (2 * HIST_MAX as u64 + 1)) as i32 - HIST_MAX) as i16;
                }
                for c in heur.cont.iter_mut().step_by(7) {
                    *c = ((rng.next_u64() % (2 * CONT_MAX as u64 + 1)) as i32 - CONT_MAX) as i16;
                }
                for back in 1..=2 {
                    heur.piece_at_ply[ply - back] = (rng.next_u64() % 13) as usize % 12;
                    heur.moves_at[ply - back] = Move::new(0, (rng.next_u64() % 64) as u8, Move::QUIET);
                }
                let n = all.len();
                heur.killers[ply] = [pick(&mut rng, n), pick(&mut rng, n)];
                let counter = pick(&mut rng, n);
                let tt_move = if rng.next_u64().is_multiple_of(4) { Move::NULL } else { pick(&mut rng, n) };

                heur.threats_at[ply] = 0;
                heur.find_threats(&board, ply);
                let mut want: Vec<Move> = all.as_slice().iter().copied().filter(|&m| m != tt_move).collect();
                want.sort_unstable_by_key(|&m| std::cmp::Reverse((heur.order_key(&board, m, tt_move, counter, ply), m.0)));
                if tt_move != Move::NULL {
                    want.insert(0, tt_move);
                }
                let mut picker = MovePicker::new(tt_move, counter);
                let mut got = Vec::new();
                while let Some(m) = picker.next(&board, &mut heur, ply) {
                    got.push(m);
                }
                assert_eq!(got, want, "{}", board.to_fen());

                // Quiet moves skipped after the first k: the same order without them, all counted.
                let (k, killers) = ((rng.next_u64() % (n as u64 + 1)) as usize, heur.killers[ply]);
                let mut picker = MovePicker::new(tt_move, counter);
                let mut got: Vec<Move> = (0..k).filter_map(|_| picker.next(&board, &mut heur, ply)).collect();
                picker.skip_quiets(&board, &killers);
                got.extend(std::iter::from_fn(|| picker.next(&board, &mut heur, ply)));
                let info = board.check_info();
                let mut place = 0..;
                want.retain(|&m| place.next().unwrap() < k || m == tt_move || !is_quiet(m, &killers) || board.gives_check(&info, m));
                assert_eq!(got, want, "skipped after {k}: {}", board.to_fen());
                assert_eq!(picker.picked, n);
                checked += 1;
                board.make_move(all.as_slice()[(rng.next_u64() % n as u64) as usize]);
            }
        }
    }

    #[test]
    fn test_format_score() {
        assert_eq!(format_score(150), "cp 150");
        assert_eq!(format_score(-80), "cp -80");
        assert_eq!(format_score(0), "cp 0");
        assert_eq!(format_score(29999), "mate 1");
        assert_eq!(format_score(-29999), "mate -1");
    }

    #[test]
    fn test_search_depth_1_finds_legal_move() {
        let mut board = Board::startpos();
        let limits = SearchLimits {
            depth: Some(1),
            ..Default::default()
        };
        let stop_flag = AtomicBool::new(false);
        let res = search_sync(&mut board, &limits, &stop_flag, None);
        assert_ne!(res.best_move, Move::NULL);
        assert_eq!(res.depth, 1);
        assert!(res.nodes > 0);
    }

    fn scores_by_depth(fen: &str, depth: usize) -> Vec<String> {
        let mut board = Board::from_fen(fen).unwrap();
        let limits = SearchLimits {
            depth: Some(depth),
            ..Default::default()
        };
        let scores = std::cell::RefCell::new(Vec::new());
        let cb = |info: &SearchInfo| scores.borrow_mut().push(info.score_str.clone());
        search_sync(&mut board, &limits, &AtomicBool::new(false), Some(&cb));
        scores.into_inner()
    }

    #[test]
    fn test_score_does_not_flip_with_depth() {
        // With quiescence, startpos stays near level at every depth (only small tempo swings,
        // never a pawn up/down alternation). The gen-2 net swings up to ~58 cp between odd and
        // even depths at startpos, so the bound is 80 rather than half a pawn.
        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        for score in scores_by_depth(start, 5) {
            let cp: i32 = score.strip_prefix("cp ").unwrap().parse().unwrap();
            assert!(cp.abs() < 80, "startpos {score}");
        }
    }

    /// Depth-1 score of one root move, `uci`.
    fn score_of_move(fen: &str, uci: &str) -> String {
        let mut board = Board::from_fen(fen).unwrap();
        let mut moves = MoveList::new();
        board.generate_legal_moves(&mut moves);
        let m = *moves.as_slice().iter().find(|m| m.to_uci() == uci).unwrap();
        let limits = SearchLimits { depth: Some(1), searchmoves: Some(vec![m]), ..Default::default() };
        let scores = std::cell::RefCell::new(Vec::new());
        let cb = |info: &SearchInfo| scores.borrow_mut().push(info.score_str.clone());
        search_sync(&mut board, &limits, &AtomicBool::new(false), Some(&cb));
        scores.into_inner().pop().unwrap()
    }

    /// A draw scores 0 or, with the noise of `draw_score`, one centipawn either way.
    fn assert_draw(score: &str) {
        assert!(["cp -1", "cp 0", "cp 1"].contains(&score), "{score} is not a draw");
    }

    #[test]
    fn test_qsearch_sees_material_draw_and_knight_promotion() {
        // Rb2 Bxb2 leaves K+B v K: a draw, not a rook down.
        assert_draw(&score_of_move("7k/8/8/8/8/2b5/8/1R5K w - - 0 1", "b1b2"));
        // After a6, f8=N# mates (f8=Q only stalemates).
        assert_eq!(score_of_move("8/p3NPBk/5K2/P7/8/8/8/8 b - - 0 1", "a7a6"), "mate -1");
    }

    /// Depth-2 score of one root move: the reply node is a full-width node (not quiescence).
    fn score_of_move_depth2(fen: &str, uci: &str) -> String {
        let mut board = Board::from_fen(fen).unwrap();
        let mut moves = MoveList::new();
        board.generate_legal_moves(&mut moves);
        let m = *moves.as_slice().iter().find(|m| m.to_uci() == uci).unwrap();
        let limits = SearchLimits { depth: Some(2), searchmoves: Some(vec![m]), ..Default::default() };
        let scores = std::cell::RefCell::new(Vec::new());
        let cb = |info: &SearchInfo| scores.borrow_mut().push(info.score_str.clone());
        search_sync(&mut board, &limits, &AtomicBool::new(false), Some(&cb));
        scores.into_inner().pop().unwrap()
    }

    #[test]
    fn test_threads_share_one_search() {
        let mut tt = TranspositionTable::new(1); // small, so the threads overwrite each other a lot
        let infos = std::cell::RefCell::new(Vec::new());
        let cb = |i: &SearchInfo| infos.borrow_mut().push((i.depth, i.nodes));
        let fens = ["r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1", "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1"];
        for fen in fens {
            for threads in [1, 4, 2] {
                let mut board = Board::from_fen(fen).unwrap();
                let limits = SearchLimits { nodes: Some(200_000), threads, ..Default::default() };
                let r = search(&mut board, &limits, &AtomicBool::new(false), Some(&cb), &mut tt);
                // The node limit is for all threads together; each may overshoot by one check interval.
                assert!((200_000..200_000 + 1100 * threads as u64).contains(&r.nodes), "{threads} threads: {} nodes", r.nodes);
                assert_eq!(tt.heur.len(), threads);
                assert_eq!(board.to_fen(), fen);
                assert!(board.is_legal(r.best_move));
                let reports = infos.take();
                assert!(reports.windows(2).all(|w| w[0] <= w[1]), "depth and nodes only grow: {reports:?}");
            }
        }
        // Mate in 2 (Rb7 cuts the rank, Ra8#), and a stop from outside ends all threads. Rb7 alone, as at low depth
        // it depends on the net whether a quiet move survives reverse futility pruning next to other winning moves.
        let mut board = Board::from_fen("6k1/8/8/8/8/8/1R6/R5K1 w - - 0 1").unwrap();
        let limits = SearchLimits { depth: Some(8), threads: 4, searchmoves: Some(vec![Move::new(9, 49, Move::QUIET)]), ..Default::default() };
        assert_eq!(format_score(search(&mut board, &limits, &AtomicBool::new(false), None, &mut tt).score), "mate 2");
        let limits = SearchLimits { infinite: true, threads: 4, ..Default::default() };
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                stop.store(true, Ordering::Relaxed);
            });
            let best = search(&mut board, &limits, &stop, None, &mut tt).best_move;
            assert!(board.is_legal(best));
        });
    }

    #[test]
    fn test_mate_and_stalemate_in_the_tree() {
        // Staged move picker: a node without legal moves is mate or stalemate, found after the loop.
        assert_eq!(score_of_move_depth2("6k1/5ppp/8/8/8/8/8/K3R3 w - - 0 1", "e1e8"), "mate 1");
        assert_draw(&score_of_move_depth2("k7/8/1Q6/8/8/8/8/K7 w - - 0 1", "a1a2"));
    }

    #[test]
    fn test_mate_on_the_hundredth_half_move_is_mate() {
        // Qf8# makes the half-move clock 100: still mate, not a 50-move draw.
        let scores = scores_by_depth("7k/8/6K1/8/8/8/8/5Q2 w - - 99 120", 3);
        assert_eq!(scores.last().unwrap(), "mate 1");
    }

    #[test]
    fn test_score_is_from_side_to_move() {
        // White is a queen up (no captures available): + for White to move, - for Black to move.
        for (stm, sign) in [("w", 1), ("b", -1)] {
            for score in scores_by_depth(&format!("4k3/pppp4/8/8/8/8/PPPP4/3QK3 {stm} - - 0 1"), 4) {
                let cp: i32 = score.strip_prefix("cp ").unwrap().parse().unwrap();
                assert!(cp * sign >= 800, "{stm} to move: {score}");
            }
        }
    }

    #[test]
    fn test_search_captures_hanging_queen() {
        // White: King d1, Queen e2
        // Black: King e8, hanging Queen e5
        let mut board = Board::from_fen("4k3/8/8/4q3/8/8/4Q3/3K4 w - - 0 1").unwrap();
        let limits = SearchLimits {
            depth: Some(2),
            ..Default::default()
        };
        let stop_flag = AtomicBool::new(false);
        let res = search_sync(&mut board, &limits, &stop_flag, None);
        // Best move should capture e5 (e2e5)
        assert_eq!(res.best_move.to_uci(), "e2e5");
    }

    #[test]
    fn test_search_repetition_rules() {
        let mut b = Board::startpos();
        let mv = |b: &Board, uci: &str| {
            let mut l = MoveList::new();
            b.generate_legal_moves(&mut l);
            *l.as_slice().iter().find(|m| m.to_uci() == uci).unwrap()
        };
        let shuffle = ["g1f3", "g8f6", "f3g1", "f6g8"];
        for u in shuffle {
            let m = mv(&b, u);
            b.make_move(m);
        }
        // Startpos has occurred twice in the game: one repeat before the root is not enough.
        assert!(!is_search_repetition(&b, b.history.len()));
        // The same repeat inside the search path counts.
        assert!(is_search_repetition(&b, 0));
        for u in shuffle {
            let m = mv(&b, u);
            b.make_move(m);
        }
        // Third occurrence before the root: draw.
        assert!(is_search_repetition(&b, b.history.len()));
    }
}
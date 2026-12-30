//! Accumulators along the current search path, updated lazily.
//!
//! `push` (before `make_move`) only records which features the move adds and removes;
//! the accumulators are brought up to date when a position is actually evaluated, by
//! walking up from the deepest entry that is already computed. Nodes that are pruned
//! before their static eval never pay for an update.
//!
//! With a mirrored net, a king crossing between files d and e flips its own side's view, and with king
//! zones it can move to another set of weights (`Network::view`): every feature of that view changes. The
//! view is then rebuilt from the last one of the same kind, which differs by a few pieces only, and undone move
//! by move down to the king's move, so that every other line below that move starts from there.

use std::sync::Arc;

use super::simd::{has_avx2, update};
use super::{feature_index, Accumulator, Network, STRIDE, ZONES};
use crate::board::Board;
use crate::movegen::types::Move;
use crate::types::{Bitboard, Color, Piece, PieceType};

/// Deepest path the search can build: 128 plies of main search plus quiescence, which
/// only makes captures (at most 30 on a board).
const STACK_SIZE: usize = 256;

/// Feature changes of one move, as plain `feature_index`es for [White's view, Black's view].
#[derive(Clone, Copy, Default)]
struct Delta {
    adds: [[u16; 2]; 2],
    subs: [[u16; 2]; 2],
    n_adds: u8,
    n_subs: u8,
}

impl Delta {
    fn add(&mut self, piece: Piece, sq: u8) {
        self.adds[self.n_adds as usize] = Self::indices(piece, sq);
        self.n_adds += 1;
    }

    fn sub(&mut self, piece: Piece, sq: u8) {
        self.subs[self.n_subs as usize] = Self::indices(piece, sq);
        self.n_subs += 1;
    }

    /// The changes that take the move back.
    fn undone(&self) -> Self {
        Self { adds: self.subs, subs: self.adds, n_adds: self.n_subs, n_subs: self.n_adds }
    }

    fn indices(piece: Piece, sq: u8) -> [u16; 2] {
        [Color::White, Color::Black].map(|c| feature_index(c, piece, sq) as u16)
    }
}

#[derive(Clone, Copy)]
struct Entry {
    /// Indexed by colour (White, Black), not by side to move; so is `view`.
    acc: [Accumulator; 2],
    /// Changes from the previous entry to this one.
    delta: Delta,
    /// `Network::view` of each colour.
    view: [u16; 2],
    /// Which views are up to date.
    computed: [bool; 2],
}

impl Network {
    /// dst = src with the changes `d`, for the view of colour `c`.
    #[inline(always)]
    fn step(&self, dst: &mut Accumulator, src: &Accumulator, d: &Delta, c: usize, view: u16, avx2: bool) {
        let add = |k: usize| &self.feature_weights[(d.adds[k][c] ^ view) as usize];
        let sub = |k: usize| &self.feature_weights[(d.subs[k][c] ^ view) as usize];
        match (d.n_adds, d.n_subs) {
            (1, 1) => update(avx2, dst, src, [add(0)], [sub(0)]),
            (1, 2) => update(avx2, dst, src, [add(0)], [sub(0), sub(1)]),
            (2, 1) => update(avx2, dst, src, [add(0), add(1)], [sub(0)]),
            (2, 2) => update(avx2, dst, src, [add(0), add(1)], [sub(0), sub(1)]),
            _ => unreachable!("a move adds 1-2 and removes 1-2 features"),
        }
    }
}

/// One view's accumulator for the pieces `pieces[colour][type]`.
#[derive(Clone)]
struct Cached {
    acc: Accumulator,
    pieces: [[Bitboard; 6]; 2],
}

pub struct NnueState {
    net: Arc<Network>,
    stack: Vec<Entry>,
    /// Last rebuilt accumulators: [colour][2 · king zone + 1 if flipped].
    cache: [Vec<Cached>; 2],
    top: usize,
    avx2: bool,
}

impl NnueState {
    /// Allocates the stack once (per search) and computes the root accumulators.
    pub fn new(net: Arc<Network>, board: &Board) -> Self {
        let empty = Entry { acc: [Accumulator::ZERO; 2], delta: Delta::default(), view: [0; 2], computed: [false; 2] };
        let none = Cached { acc: net.feature_bias, pieces: [[Bitboard::EMPTY; 6]; 2] };
        let cache = [vec![none.clone(); 2 * ZONES], vec![none; 2 * ZONES]];
        let mut state = Self { net, stack: vec![empty; STACK_SIZE], cache, top: 0, avx2: has_avx2() };
        state.reset(board);
        state
    }

    /// Recomputes the bottom entry from `board` and forgets the path above it.
    pub fn reset(&mut self, board: &Board) {
        self.top = 0;
        let root = &mut self.stack[0];
        root.acc = Color::ALL.map(|c| self.net.refresh(board, c));
        root.view = Color::ALL.map(|c| self.net.view(c, board.king_square(c)));
        root.computed = [true; 2];
    }

    /// Records `m`, about to be made on `board` (call before `make_move`).
    #[inline]
    pub fn push(&mut self, board: &Board, m: Move) {
        let from = m.from_sq();
        let to = m.to_sq();
        let piece = board.piece_at(from).expect("moving piece must exist on board");
        let us = piece.color;
        let mut delta = Delta::default();
        if m.is_castle() {
            let (rook_from, rook_to) = match (us, m.is_king_castle()) {
                (Color::White, true) => (7, 5),
                (Color::White, false) => (0, 3),
                (Color::Black, true) => (63, 61),
                (Color::Black, false) => (56, 59),
            };
            let rook = Piece::new(us, PieceType::Rook);
            delta.sub(piece, from);
            delta.add(piece, to);
            delta.sub(rook, rook_from);
            delta.add(rook, rook_to);
        } else {
            delta.sub(piece, from);
            let placed = m.promotion_piece().map_or(piece, |pt| Piece::new(us, pt));
            delta.add(placed, to);
            if m.is_en_passant() {
                let victim_sq = if us == Color::White { to - 8 } else { to + 8 };
                delta.sub(Piece::new(!us, PieceType::Pawn), victim_sq);
            } else if let Some(captured) = board.piece_at(to) {
                delta.sub(captured, to);
            }
        }
        let mut view = self.stack[self.top].view;
        if piece.piece_type == PieceType::King {
            view[us.index()] = self.net.view(us, to);
        }
        self.top += 1;
        debug_assert!(self.top < STACK_SIZE, "NNUE stack overflow");
        let e = &mut self.stack[self.top];
        e.delta = delta;
        e.view = view;
        e.computed = [false; 2];
    }

    /// Drops the entry of the move just unmade (call after `unmake_move`).
    #[inline]
    pub fn pop(&mut self) {
        self.top -= 1;
    }

    /// Static evaluation of `board` (the position at the top of the stack), side to move's view.
    #[inline]
    pub fn evaluate(&mut self, board: &Board) -> i32 {
        self.catch_up(board);
        let e = &self.stack[self.top];
        let stm = board.side_to_move.index();
        self.net.output(&e.acc[stm], &e.acc[stm ^ 1], self.avx2)
    }

    /// Brings both views of the top entry (the position `board`) up to date.
    fn catch_up(&mut self, board: &Board) {
        for color in Color::ALL {
            let c = color.index();
            let view = self.stack[self.top].view[c];
            let mut from = self.top;
            while !self.stack[from].computed[c] && self.stack[from].view[c] == view {
                from -= 1; // the bottom entry is always computed
            }
            if self.stack[from].view[c] == view {
                for i in from + 1..=self.top {
                    let (below, above) = self.stack.split_at_mut(i);
                    self.net.step(&mut above[0].acc[c], &below[i - 1].acc[c], &above[0].delta, c, view, self.avx2);
                    above[0].computed[c] = true;
                }
            } else {
                // The king's move led to entry from + 1.
                self.rebuild(board, color, view);
                for i in (from + 2..=self.top).rev() {
                    let (below, above) = self.stack.split_at_mut(i);
                    self.net.step(&mut below[i - 1].acc[c], &above[0].acc[c], &above[0].delta.undone(), c, view, self.avx2);
                    below[i - 1].computed[c] = true;
                }
            }
        }
    }

    /// Computes the top entry's accumulator for `color` from the cached one of the same `view`.
    #[cold]
    fn rebuild(&mut self, board: &Board, color: Color, view: u16) {
        let Cached { acc, pieces } = &mut self.cache[color.index()][view as usize / STRIDE * 2 + view as usize % 2];
        for side in Color::ALL {
            for pt in PieceType::ALL {
                let old = &mut pieces[side.index()][pt.index()];
                let now = board.pieces[pt.index()] & board.colors[side.index()];
                let row = |sq| &self.net.feature_weights[feature_index(color, Piece::new(side, pt), sq) ^ view as usize].vals;
                for sq in now & !*old {
                    acc.vals.iter_mut().zip(row(sq)).for_each(|(a, w)| *a = a.wrapping_add(*w));
                }
                for sq in *old & !now {
                    acc.vals.iter_mut().zip(row(sq)).for_each(|(a, w)| *a = a.wrapping_sub(*w));
                }
                *old = now;
            }
        }
        let top = &mut self.stack[self.top];
        top.acc[color.index()] = *acc;
        top.computed[color.index()] = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::zobrist::SplitMix64;
    use crate::movegen::types::MoveList;
    use crate::nnue::tests::{mirrored_net, random_net};

    /// Random walks through positions with castling, en passant, promotions and captures;
    /// the incremental eval must equal a full refresh after every make and unmake.
    #[test]
    fn incremental_matches_refresh() {
        for net in [random_net(5), mirrored_net(5)] {
            check_incremental(Arc::from(net));
        }
    }

    fn check_incremental(net: Arc<Network>) {
        let mut rng = SplitMix64::new(99);
        for fen in [
            "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
            "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
            "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        ] {
            for _ in 0..20 {
                let mut board = Board::from_fen(fen).unwrap();
                let mut state = NnueState::new(net.clone(), &board);
                let mut path = Vec::new();
                for _ in 0..40 {
                    let mut moves = MoveList::new();
                    board.generate_legal_moves(&mut moves);
                    if moves.is_empty() {
                        break;
                    }
                    let m = moves.as_slice()[(rng.next_u64() % moves.len() as u64) as usize];
                    state.push(&board, m);
                    let undo = board.make_move(m);
                    path.push((m, undo));
                    // Evaluate only sometimes, so several lazy deltas pile up in between.
                    if rng.next_u64().is_multiple_of(3) {
                        assert_eq!(state.evaluate(&board), net.evaluate_from_scratch(&board), "{}", board.to_fen());
                    }
                }
                while let Some((m, undo)) = path.pop() {
                    board.unmake_move(m, &undo);
                    state.pop();
                    if rng.next_u64().is_multiple_of(4) {
                        assert_eq!(state.evaluate(&board), net.evaluate_from_scratch(&board), "{}", board.to_fen());
                    }
                }
                assert_eq!(state.evaluate(&board), net.evaluate_from_scratch(&board));
            }
        }
    }
}

//! Static evaluation as the search sees it. Every make/unmake and static eval in the search
//! goes through here, so that the net's accumulators follow the search path.

use crate::board::make_move::UndoState;
use crate::board::Board;
use crate::movegen::types::Move;
use crate::nnue::NnueState;

/// Slots of the eval cache (a power of two), 8 bytes each.
const CACHE: usize = 1 << 17;

pub struct Evaluator {
    nnue: NnueState,
    /// Evals by position: the key with its low 16 bits replaced by the eval. A quarter of the evals
    /// are repeats: a node cut by its eval alone leaves no TT entry.
    cache: Box<[u64]>,
}

impl Evaluator {
    /// Evaluator for a search from `board`, with the net active now.
    pub fn new(board: &Board) -> Self {
        Self { nnue: NnueState::new(crate::nnue::active(), board), cache: vec![0; CACHE].into_boxed_slice() }
    }

    #[inline(always)]
    pub fn make_move(&mut self, board: &mut Board, m: Move) -> UndoState {
        self.nnue.push(board, m);
        board.make_move(m)
    }

    /// Starts loading the slot of `key` in the eval cache.
    #[inline(always)]
    pub fn prefetch(&self, key: u64) {
        crate::nnue::simd::prefetch(self.cache.as_ptr().wrapping_add(key as usize & (CACHE - 1)));
    }

    #[inline(always)]
    pub fn unmake_move(&mut self, board: &mut Board, m: Move, undo: &UndoState) {
        board.unmake_move(m, undo);
        self.nnue.pop();
    }

    /// Static eval in centipawns from the side to move's view. The net overrates endgame
    /// advantages, so its eval is damped with few pieces on the board: factor 1 from 24 pieces
    /// on, 0.86 at 15, 0.69 at 4.
    #[inline(always)]
    pub fn evaluate(&mut self, board: &Board) -> i32 {
        let key = board.zobrist_hash();
        let slot = &mut self.cache[key as usize & (CACHE - 1)];
        if (*slot ^ key) >> 16 == 0 {
            return *slot as i16 as i32;
        }
        let pieces = (board.colors[0] | board.colors[1]).count() as i32;
        let eval = self.nnue.evaluate(board) * (160 + 4 * pieces).min(256) / 256;
        *slot = key & !0xFFFF | eval as i16 as u16 as u64;
        eval
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::zobrist::SplitMix64;
    use crate::movegen::types::MoveList;

    /// Along random games, back and forth: an eval from the cache equals the one a fresh evaluator computes.
    #[test]
    fn cached_evals_match_fresh_ones() {
        let mut rng = SplitMix64::new(0xCAC4_E001);
        let (mut board, mut hits) = (Board::startpos(), 0);
        let mut eval = Evaluator::new(&board);
        for _ in 0..30 {
            let mut path = Vec::new();
            for _ in 0..60 {
                let mut moves = MoveList::new();
                board.generate_legal_moves(&mut moves);
                if moves.is_empty() {
                    break;
                }
                let m = moves.as_slice()[(rng.next_u64() % moves.len().min(4) as u64) as usize];
                path.push((m, eval.make_move(&mut board, m)));
                let key = board.zobrist_hash();
                hits += ((eval.cache[key as usize & (CACHE - 1)] ^ key) >> 16 == 0) as usize;
                assert_eq!(eval.evaluate(&board), Evaluator::new(&board).evaluate(&board), "{}", board.to_fen());
            }
            while let Some((m, undo)) = path.pop() {
                eval.unmake_move(&mut board, m, &undo);
                assert_eq!(eval.evaluate(&board), Evaluator::new(&board).evaluate(&board), "{}", board.to_fen());
            }
        }
        assert!(hits > 30, "{hits} evals from the cache");
    }
}

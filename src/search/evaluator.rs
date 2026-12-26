//! Static evaluation as the search sees it. Every make/unmake and static eval in the search
//! goes through here, so that the net's accumulators follow the search path.

use crate::board::make_move::UndoState;
use crate::board::Board;
use crate::movegen::types::Move;
use crate::nnue::NnueState;

pub struct Evaluator {
    nnue: NnueState,
}

impl Evaluator {
    /// Evaluator for a search from `board`, with the net active now.
    pub fn new(board: &Board) -> Self {
        Self { nnue: NnueState::new(crate::nnue::active(), board) }
    }

    #[inline(always)]
    pub fn make_move(&mut self, board: &mut Board, m: Move) -> UndoState {
        self.nnue.push(board, m);
        board.make_move(m)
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
        let pieces = (board.colors[0] | board.colors[1]).count() as i32;
        self.nnue.evaluate(board) * (160 + 4 * pieces).min(256) / 256
    }
}

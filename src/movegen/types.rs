use std::mem::MaybeUninit;
use std::fmt;
use std::ops::Deref;
use crate::types::{PieceType, Square};

#[derive(Copy, Clone, PartialEq, Eq, Default, Hash)]
#[repr(transparent)]
pub struct Move(pub u16);

impl Move {
    pub const NULL: Move = Move(0);

    pub const QUIET: u16 = 0x0;
    pub const DOUBLE_PAWN_PUSH: u16 = 0x1;
    pub const KING_CASTLE: u16 = 0x2;
    pub const QUEEN_CASTLE: u16 = 0x3;
    pub const CAPTURE: u16 = 0x4;
    pub const EN_PASSANT: u16 = 0x5;

    pub const PROMO_KNIGHT: u16 = 0x8;
    pub const PROMO_BISHOP: u16 = 0x9;
    pub const PROMO_ROOK: u16 = 0xA;
    pub const PROMO_QUEEN: u16 = 0xB;

    pub const PROMO_CAP_KNIGHT: u16 = 0xC;
    pub const PROMO_CAP_BISHOP: u16 = 0xD;
    pub const PROMO_CAP_ROOK: u16 = 0xE;
    pub const PROMO_CAP_QUEEN: u16 = 0xF;

    #[inline(always)]
    pub fn new(from: u8, to: u8, flags: u16) -> Self {
        debug_assert!(from < 64);
        debug_assert!(to < 64);
        debug_assert!(flags <= 0xF);
        Move((from as u16) | ((to as u16) << 6) | (flags << 12))
    }

    #[inline(always)]
    pub fn from_sq(self) -> u8 {
        (self.0 & 0x3F) as u8
    }

    #[inline(always)]
    pub fn to_sq(self) -> u8 {
        ((self.0 >> 6) & 0x3F) as u8
    }

    #[inline(always)]
    pub fn flags(self) -> u16 {
        self.0 >> 12
    }

    #[inline(always)]
    pub fn is_capture(self) -> bool {
        (self.0 & 0x4000) != 0
    }

    #[inline(always)]
    pub fn is_promotion(self) -> bool {
        (self.0 & 0x8000) != 0
    }

    #[inline(always)]
    pub fn is_castle(self) -> bool {
        (self.flags() & 0xE) == 0x2
    }

    #[inline(always)]
    pub fn is_king_castle(self) -> bool {
        self.flags() == Self::KING_CASTLE
    }

    #[inline(always)]
    pub fn is_queen_castle(self) -> bool {
        self.flags() == Self::QUEEN_CASTLE
    }

    #[inline(always)]
    pub fn is_en_passant(self) -> bool {
        self.flags() == Self::EN_PASSANT
    }

    #[inline(always)]
    pub fn is_double_push(self) -> bool {
        self.flags() == Self::DOUBLE_PAWN_PUSH
    }

    #[inline(always)]
    pub fn promotion_piece(self) -> Option<PieceType> {
        if !self.is_promotion() {
            return None;
        }
        match self.flags() & 0x3 {
            0 => Some(PieceType::Knight),
            1 => Some(PieceType::Bishop),
            2 => Some(PieceType::Rook),
            _ => Some(PieceType::Queen),
        }
    }

    pub fn to_uci(self) -> String {
        // UCI's null move, e.g. `bestmove 0000` when the side to move has no legal move.
        if self == Move::NULL {
            return "0000".to_string();
        }
        let from = Square::from_u8(self.from_sq()).to_str();
        let to = Square::from_u8(self.to_sq()).to_str();
        if let Some(promo) = self.promotion_piece() {
            format!("{}{}{}", from, to, promo.to_char())
        } else {
            format!("{}{}", from, to)
        }
    }
}

impl fmt::Debug for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Move({})", self.to_uci())
    }
}

impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_uci())
    }
}

/// Fixed-capacity move list. The slots past `count` are never read, so they are left
/// uninitialised: zeroing 256 moves per list (several lists per node) showed up in profiles.
#[derive(Copy, Clone)]
pub struct MoveList {
    moves: [MaybeUninit<Move>; 256],
    // Private: the unsafe slices rely on every slot below `count` having been written.
    count: usize,
}

impl MoveList {
    #[inline(always)]
    pub fn new() -> Self {
        Self {
            moves: [MaybeUninit::uninit(); 256],
            count: 0,
        }
    }

    #[inline(always)]
    pub fn push(&mut self, m: Move) {
        // Bounds-checked: a list reused without clearing panics instead of writing past the end.
        self.moves[self.count].write(m);
        self.count += 1;
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        self.count
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[inline(always)]
    pub fn clear(&mut self) {
        self.count = 0;
    }

    #[inline(always)]
    pub fn as_slice(&self) -> &[Move] {
        // SAFETY: the first `count` slots were written by `push` or `as_mut_slice` users.
        unsafe { std::slice::from_raw_parts(self.moves.as_ptr().cast::<Move>(), self.count) }
    }

    #[inline(always)]
    pub fn as_mut_slice(&mut self) -> &mut [Move] {
        // SAFETY: as in `as_slice`.
        unsafe { std::slice::from_raw_parts_mut(self.moves.as_mut_ptr().cast::<Move>(), self.count) }
    }

    /// Drops the moves `keep` rejects, in order. Returns how many.
    #[inline(always)]
    pub fn retain(&mut self, keep: impl Fn(Move) -> bool) -> usize {
        let moves = self.as_mut_slice();
        let (mut kept, len) = (0, moves.len());
        for i in 0..len {
            let m = moves[i];
            moves[kept] = m;
            kept += keep(m) as usize;
        }
        self.truncate(kept);
        len - kept
    }

    /// Keeps the first `n` moves (`n` ≤ `len`).
    #[inline(always)]
    pub fn truncate(&mut self, n: usize) {
        self.count = self.count.min(n);
    }
}

impl Default for MoveList {
    #[inline(always)]
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for MoveList {
    type Target = [Move];
    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl fmt::Debug for MoveList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_move_list_initialised_prefix() {
        let mut l = MoveList::new();
        for i in 0..256u16 {
            l.push(Move(i));
        }
        assert_eq!(l.len(), 256);
        assert!(l.iter().enumerate().all(|(i, m)| m.0 == i as u16));
        l.as_mut_slice().reverse();
        l.truncate(300);
        assert_eq!(l.len(), 256);
        l.truncate(3);
        assert_eq!(l.as_slice(), &[Move(255), Move(254), Move(253)]);
        let copy = l;
        l.clear();
        assert!(l.is_empty() && l.as_slice().is_empty());
        l.push(Move(7));
        assert_eq!((l.as_slice(), copy.len()), (&[Move(7)][..], 3));
    }

    #[test]
    fn test_null_move_uci() {
        assert_eq!(Move::NULL.to_uci(), "0000");
    }

    #[test]
    fn test_move_encoding() {
        let m = Move::new(Square::E2 as u8, Square::E4 as u8, Move::DOUBLE_PAWN_PUSH);
        assert_eq!(m.from_sq(), Square::E2 as u8);
        assert_eq!(m.to_sq(), Square::E4 as u8);
        assert_eq!(m.flags(), Move::DOUBLE_PAWN_PUSH);
        assert!(m.is_double_push());
        assert!(!m.is_capture());
        assert!(!m.is_promotion());
        assert_eq!(m.to_uci(), "e2e4");

        let promo = Move::new(Square::E7 as u8, Square::E8 as u8, Move::PROMO_QUEEN);
        assert!(promo.is_promotion());
        assert_eq!(promo.promotion_piece(), Some(PieceType::Queen));
        assert_eq!(promo.to_uci(), "e7e8q");

        let promo_cap = Move::new(Square::E7 as u8, Square::F8 as u8, Move::PROMO_CAP_KNIGHT);
        assert!(promo_cap.is_promotion());
        assert!(promo_cap.is_capture());
        assert_eq!(promo_cap.promotion_piece(), Some(PieceType::Knight));
        assert_eq!(promo_cap.to_uci(), "e7f8n");
    }

    #[test]
    fn test_movelist_stack_operations() {
        let mut list = MoveList::new();
        assert!(list.is_empty());
        assert_eq!(list.len(), 0);

        let m1 = Move::new(0, 1, Move::QUIET);
        let m2 = Move::new(2, 3, Move::CAPTURE);
        list.push(m1);
        list.push(m2);

        assert_eq!(list.len(), 2);
        assert!(!list.is_empty());
        assert_eq!(list[0], m1);
        assert_eq!(list[1], m2);

        list.clear();
        assert!(list.is_empty());
    }
}


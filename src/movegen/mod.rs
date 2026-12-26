pub mod attacks;
pub mod magic_constants;
pub mod magics;
pub mod types;

use crate::board::Board;
use crate::board::fen::{BLACK_OO, BLACK_OOO, WHITE_OO, WHITE_OOO};
use crate::movegen::attacks::{between, get_king_attacks, get_knight_attacks, get_pawn_attacks, line};
use crate::movegen::magics::{get_bishop_attacks, get_queen_attacks, get_rook_attacks};
use crate::movegen::types::{Move, MoveList};
use crate::types::{Bitboard, Color, PieceType};


// Move kinds `generate` lists (const parameter).
const GEN_ALL: u8 = 0;
/// Captures plus non-capturing queen and knight promotions (quiescence).
const GEN_NOISY: u8 = 1;
const GEN_CAPTURES: u8 = 2;
const GEN_QUIETS: u8 = 3;

/// What decides whether a move checks the opponent, the same for all moves of a position.
pub struct CheckInfo {
    ksq: u8,
    /// By piece type: the squares it would attack the king from.
    squares: [Bitboard; 6],
    /// Our pieces that stand alone between one of our sliders and the king.
    blockers: Bitboard,
}

impl Board {
    /// Whether the side to move can legally take en passant on `ep`: some pawn beside the
    /// double-pushed one takes without leaving its king in check. Only then is `ep` part of the
    /// position (hash, repetitions).
    pub(crate) fn has_legal_ep(&self, ep: u8) -> bool {
        let us = self.side_to_move;
        let them = !us;
        let victim = if us == Color::White { ep - 8 } else { ep + 8 };
        let ksq = self.king_square(us);
        let them_occ = self.colors[them.index()];
        let pawns = self.pieces[PieceType::Pawn.index()];
        // A knight check, or a pawn check by another pawn, is not answered by the capture.
        let other_pawn_checks = get_pawn_attacks(us, ksq) & pawns & them_occ & !Bitboard(1u64 << victim);
        let knight_checks = get_knight_attacks(ksq) & self.pieces[PieceType::Knight.index()] & them_occ;
        if (other_pawn_checks | knight_checks).is_not_empty() {
            return false;
        }
        let queens = self.pieces[PieceType::Queen.index()];
        let straights = (self.pieces[PieceType::Rook.index()] | queens) & them_occ;
        let diags = (self.pieces[PieceType::Bishop.index()] | queens) & them_occ;
        let takers = get_pawn_attacks(them, ep) & pawns & self.colors[us.index()];
        takers.into_iter().any(|from| {
            let occ = Bitboard((self.occupied().0 ^ (1u64 << from) ^ (1u64 << victim)) | (1u64 << ep));
            (get_rook_attacks(ksq, occ) & straights).is_empty() && (get_bishop_attacks(ksq, occ) & diags).is_empty()
        })
    }

    pub fn is_square_attacked_by(&self, sq: u8, by: Color, occ: Bitboard) -> bool {
        let them_occ = self.colors[by.index()];

        // Knight attacks
        if (get_knight_attacks(sq) & self.pieces[PieceType::Knight.index()] & them_occ).is_not_empty() {
            return true;
        }

        // Pawn attacks
        let pawn_attacker_sqs = get_pawn_attacks(!by, sq);
        if (pawn_attacker_sqs & self.pieces[PieceType::Pawn.index()] & them_occ).is_not_empty() {
            return true;
        }

        // King attacks
        if (get_king_attacks(sq) & self.pieces[PieceType::King.index()] & them_occ).is_not_empty() {
            return true;
        }

        // Bishop / Queen diagonal attacks
        let diags = self.pieces[PieceType::Bishop.index()] | self.pieces[PieceType::Queen.index()];
        if (get_bishop_attacks(sq, occ) & diags & them_occ).is_not_empty() {
            return true;
        }

        // Rook / Queen straight attacks
        let straights = self.pieces[PieceType::Rook.index()] | self.pieces[PieceType::Queen.index()];
        (get_rook_attacks(sq, occ) & straights & them_occ).is_not_empty()
    }

    /// Every square a piece of `by` attacks.
    pub fn attacks_of(&self, by: Color) -> Bitboard {
        let (own, occ) = (self.colors[by.index()], self.occupied());
        let of = |pt: PieceType| self.pieces[pt.index()] & own;
        let (pawns, queens) = (of(PieceType::Pawn), of(PieceType::Queen));
        let mut all = get_king_attacks(self.king_square(by))
            | match by {
                Color::White => pawns.shift_north_east() | pawns.shift_north_west(),
                Color::Black => pawns.shift_south_east() | pawns.shift_south_west(),
            };
        for sq in of(PieceType::Knight) {
            all |= get_knight_attacks(sq);
        }
        for sq in of(PieceType::Bishop) | queens {
            all |= get_bishop_attacks(sq, occ);
        }
        for sq in of(PieceType::Rook) | queens {
            all |= get_rook_attacks(sq, occ);
        }
        all
    }

    #[inline(always)]
    pub fn is_in_check(&self) -> bool {
        let us = self.side_to_move;
        let ksq = self.king_square(us);
        self.is_square_attacked_by(ksq, !us, self.occupied())
    }

    pub fn generate_legal_moves(&self, moves: &mut MoveList) {
        self.generate::<GEN_ALL>(moves);
    }

    /// The legal moves quiescence searches when not in check: captures (en passant included)
    /// and queen or knight promotions, in the order `generate_legal_moves` lists them.
    pub fn generate_noisy_moves(&self, moves: &mut MoveList) {
        self.generate::<GEN_NOISY>(moves);
    }

    /// Every legal capture (en passant and capturing promotions to any piece included).
    /// With `generate_quiet_moves` it splits `generate_legal_moves` by `Move::is_capture`.
    pub fn generate_captures(&self, moves: &mut MoveList) {
        self.generate::<GEN_CAPTURES>(moves);
    }

    /// Every legal move that captures nothing: quiet moves, pawn pushes, castling and
    /// non-capturing promotions to any piece.
    pub fn generate_quiet_moves(&self, moves: &mut MoveList) {
        self.generate::<GEN_QUIETS>(moves);
    }

    /// Whether the king has a legal move to an empty square (quiescence stalemate test: then
    /// the position is no stalemate, without generating every move).
    pub fn king_has_quiet_move(&self) -> bool {
        let us = self.side_to_move;
        let ksq = self.king_square(us);
        let vacated = self.occupied() ^ Bitboard::from_sq(ksq);
        (get_king_attacks(ksq) & !self.occupied()).into_iter().any(|to| !self.is_square_attacked_by(to, !us, vacated))
    }

    /// Whether `m` is legal here, without generating the move list: a TT move may come from
    /// another position on a key collision. Rare kinds (castling, en passant, promotions) are
    /// looked up in the full list.
    pub fn is_legal(&self, m: Move) -> bool {
        if m == Move::NULL {
            return false;
        }
        if m.is_castle() || m.is_en_passant() || m.is_promotion() {
            let mut moves = MoveList::new();
            self.generate_legal_moves(&mut moves);
            return moves.as_slice().contains(&m);
        }
        let flags = m.flags();
        if flags != Move::QUIET && flags != Move::CAPTURE && flags != Move::DOUBLE_PAWN_PUSH {
            return false;
        }
        let us = self.side_to_move;
        let (from, to) = (m.from_sq(), m.to_sq());
        let us_occ = self.colors[us.index()];
        let them_occ = self.colors[(!us).index()];
        let occ = self.occupied();
        let Some(piece) = self.piece_at(from).filter(|p| p.color == us) else {
            return false;
        };
        if us_occ.contains(to) || m.is_capture() != them_occ.contains(to) {
            return false;
        }
        if m.is_double_push() && piece.piece_type != PieceType::Pawn {
            return false;
        }
        let reaches = match piece.piece_type {
            PieceType::Pawn => {
                let (fwd, start_rank, last_rank) = if us == Color::White { (8i32, 1, 7) } else { (-8i32, 6, 0) };
                let one = (from as i32 + fwd) as u8;
                if to / 8 == last_rank {
                    false // only as a promotion
                } else if m.is_double_push() {
                    from / 8 == start_rank && to as i32 == from as i32 + 2 * fwd && !occ.contains(one) && !occ.contains(to)
                } else if m.is_capture() {
                    get_pawn_attacks(us, from).contains(to)
                } else {
                    to == one && !occ.contains(to)
                }
            }
            PieceType::Knight => get_knight_attacks(from).contains(to),
            PieceType::Bishop => get_bishop_attacks(from, occ).contains(to),
            PieceType::Rook => get_rook_attacks(from, occ).contains(to),
            PieceType::Queen => get_queen_attacks(from, occ).contains(to),
            PieceType::King => get_king_attacks(from).contains(to),
        };
        if !reaches {
            return false;
        }
        // Our king must not be attacked afterwards (a captured piece attacks nothing).
        let ksq = if piece.piece_type == PieceType::King { to } else { self.king_square(us) };
        let to_bb = Bitboard::from_sq(to);
        let occ_after = (occ ^ Bitboard::from_sq(from)) | to_bb;
        let p = &self.pieces;
        let queens = p[PieceType::Queen.index()];
        let attackers = (get_knight_attacks(ksq) & p[PieceType::Knight.index()])
            | (get_pawn_attacks(us, ksq) & p[PieceType::Pawn.index()])
            | (get_king_attacks(ksq) & p[PieceType::King.index()])
            | (get_bishop_attacks(ksq, occ_after) & (p[PieceType::Bishop.index()] | queens))
            | (get_rook_attacks(ksq, occ_after) & (p[PieceType::Rook.index()] | queens));
        (attackers & them_occ & !to_bb).is_empty()
    }

    pub fn check_info(&self) -> CheckInfo {
        let us = self.side_to_move;
        let ksq = self.king_square(!us);
        let (own, occ) = (self.colors[us.index()], self.occupied());
        let of = |pt: PieceType| self.pieces[pt.index()] & own;
        let (straight, diag) = (get_rook_attacks(ksq, occ), get_bishop_attacks(ksq, occ));
        // Our sliders that see the king once our first piece on each line is gone.
        let sliders = (get_rook_attacks(ksq, occ ^ (straight & own)) & (of(PieceType::Rook) | of(PieceType::Queen)))
            | (get_bishop_attacks(ksq, occ ^ (diag & own)) & (of(PieceType::Bishop) | of(PieceType::Queen)));
        let mut blockers = Bitboard::EMPTY;
        for sq in sliders {
            blockers |= between(ksq, sq) & own;
        }
        CheckInfo {
            ksq,
            squares: [get_pawn_attacks(!us, ksq), get_knight_attacks(ksq), diag, straight, diag | straight, Bitboard::EMPTY],
            blockers,
        }
    }

    /// Whether `m`, legal here, checks the opponent, read off the position instead of making the
    /// move. `info` is this position's `check_info`.
    #[inline(always)]
    pub fn gives_check(&self, info: &CheckInfo, m: Move) -> bool {
        if m.is_castle() || m.is_en_passant() || m.is_promotion() {
            return self.rare_move_gives_check(m);
        }
        let (from, to) = (m.from_sq(), m.to_sq());
        let direct = self.piece_at(from).is_some_and(|p| info.squares[p.piece_type.index()].contains(to));
        direct || (info.blockers.contains(from) && !line(info.ksq, from).contains(to))
    }

    /// `gives_check` for moves that change more than one piece or square (any move works).
    fn rare_move_gives_check(&self, m: Move) -> bool {
        let us = self.side_to_move;
        let ksq = self.king_square(!us);
        let (from, to) = (Bitboard::from_sq(m.from_sq()), Bitboard::from_sq(m.to_sq()));
        let own = self.colors[us.index()] & !from;
        let queens = self.pieces[PieceType::Queen.index()];
        let mut straights = (self.pieces[PieceType::Rook.index()] | queens) & own;
        let mut diags = (self.pieces[PieceType::Bishop.index()] | queens) & own;
        let mut occ = (self.occupied() & !from) | to;
        if m.is_en_passant() {
            occ &= !Bitboard::from_sq(if us == Color::White { m.to_sq() - 8 } else { m.to_sq() + 8 });
        } else if m.is_castle() {
            // The rook leaves its corner for the square the king passed over.
            let (corner, passed) = if m.is_king_castle() { (m.to_sq() + 1, m.to_sq() - 1) } else { (m.to_sq() - 2, m.to_sq() + 1) };
            let (corner, passed) = (Bitboard::from_sq(corner), Bitboard::from_sq(passed));
            occ = (occ & !corner) | passed;
            straights = (straights & !corner) | passed;
        }
        match m.promotion_piece().or(self.piece_at(m.from_sq()).map(|p| p.piece_type)) {
            Some(PieceType::Pawn) if get_pawn_attacks(us, m.to_sq()).contains(ksq) => return true,
            Some(PieceType::Knight) if get_knight_attacks(m.to_sq()).contains(ksq) => return true,
            Some(PieceType::Bishop) => diags |= to,
            Some(PieceType::Rook) => straights |= to,
            Some(PieceType::Queen) => (straights, diags) = (straights | to, diags | to),
            _ => {}
        }
        ((get_rook_attacks(ksq, occ) & straights) | (get_bishop_attacks(ksq, occ) & diags)).is_not_empty()
    }

    fn generate<const MODE: u8>(&self, moves: &mut MoveList) {
        let quiets = MODE == GEN_ALL || MODE == GEN_QUIETS; // non-capturing moves of every kind
        let captures = MODE != GEN_QUIETS;
        let qn_promos = MODE != GEN_CAPTURES; // non-capturing queen and knight promotions
        let us = self.side_to_move;
        let them = !us;
        let ksq = self.king_square(us);
        let occ = self.occupied();
        let us_occ = self.colors[us.index()];
        let them_occ = self.colors[them.index()];

        // 1. Calculate checkers
        let knight_checkers = get_knight_attacks(ksq) & self.pieces[PieceType::Knight.index()] & them_occ;
        let pawn_checkers = get_pawn_attacks(us, ksq) & self.pieces[PieceType::Pawn.index()] & them_occ;
        let diag_checkers = get_bishop_attacks(ksq, occ)
            & (self.pieces[PieceType::Bishop.index()] | self.pieces[PieceType::Queen.index()])
            & them_occ;
        let straight_checkers = get_rook_attacks(ksq, occ)
            & (self.pieces[PieceType::Rook.index()] | self.pieces[PieceType::Queen.index()])
            & them_occ;

        let checkers = knight_checkers | pawn_checkers | diag_checkers | straight_checkers;
        let num_checkers = checkers.count();

        // 2. Generate King moves
        let king_vacated_occ = occ ^ Bitboard::from_sq(ksq);
        // Squares the pieces (not pawns) may move to: everything, or only captures.
        let piece_targets = match MODE {
            GEN_ALL => !us_occ,
            GEN_QUIETS => !occ,
            _ => them_occ,
        };
        let king_targets = get_king_attacks(ksq) & piece_targets;
        for to in king_targets {
            if !self.is_square_attacked_by(to, them, king_vacated_occ) {
                if them_occ.contains(to) {
                    moves.push(Move::new(ksq, to, Move::CAPTURE));
                } else {
                    moves.push(Move::new(ksq, to, Move::QUIET));
                }
            }
        }

        // If double check, ONLY king moves are legal!
        if num_checkers >= 2 {
            return;
        }

        // 3. Determine check evasion mask
        let check_mask = if num_checkers == 1 {
            let checker_sq = checkers.lsb();
            Bitboard::from_sq(checker_sq) | between(ksq, checker_sq)
        } else {
            Bitboard::ALL
        };

        // 4. Castling moves (only when not in check)
        if num_checkers == 0 && quiets {
            if us == Color::White {
                // White Kingside: E1(4) -> G1(6), Rook H1(7) -> F1(5)
                if self.castling_rights & WHITE_OO != 0 {
                    let path_mask = (1u64 << 5) | (1u64 << 6);
                    if (occ.0 & path_mask) == 0
                        && !self.is_square_attacked_by(5, Color::Black, occ)
                        && !self.is_square_attacked_by(6, Color::Black, occ)
                    {
                        moves.push(Move::new(4, 6, Move::KING_CASTLE));
                    }
                }
                // White Queenside: E1(4) -> C1(2), Rook A1(0) -> D1(3)
                if self.castling_rights & WHITE_OOO != 0 {
                    let path_mask = (1u64 << 1) | (1u64 << 2) | (1u64 << 3);
                    if (occ.0 & path_mask) == 0
                        && !self.is_square_attacked_by(3, Color::Black, occ)
                        && !self.is_square_attacked_by(2, Color::Black, occ)
                    {
                        moves.push(Move::new(4, 2, Move::QUEEN_CASTLE));
                    }
                }
            } else {
                // Black Kingside: E8(60) -> G8(62), Rook H8(63) -> F8(61)
                if self.castling_rights & BLACK_OO != 0 {
                    let path_mask = (1u64 << 61) | (1u64 << 62);
                    if (occ.0 & path_mask) == 0
                        && !self.is_square_attacked_by(61, Color::White, occ)
                        && !self.is_square_attacked_by(62, Color::White, occ)
                    {
                        moves.push(Move::new(60, 62, Move::KING_CASTLE));
                    }
                }
                // Black Queenside: E8(60) -> C8(58), Rook A8(56) -> D8(59)
                if self.castling_rights & BLACK_OOO != 0 {
                    let path_mask = (1u64 << 57) | (1u64 << 58) | (1u64 << 59);
                    if (occ.0 & path_mask) == 0
                        && !self.is_square_attacked_by(59, Color::White, occ)
                        && !self.is_square_attacked_by(58, Color::White, occ)
                    {
                        moves.push(Move::new(60, 58, Move::QUEEN_CASTLE));
                    }
                }
            }
        }

        // 5. Pin calculations
        let mut pinned_bb = Bitboard::EMPTY;
        let mut pin_ray = [Bitboard::ALL; 64];

        // Diagonal pinners
        let candidate_diag_pinners = get_bishop_attacks(ksq, Bitboard::EMPTY)
            & (self.pieces[PieceType::Bishop.index()] | self.pieces[PieceType::Queen.index()])
            & them_occ;
        for pinner_sq in candidate_diag_pinners {
            let ray = between(ksq, pinner_sq);
            let blockers = ray & occ;
            if blockers.count() == 1 {
                let blocker_sq = blockers.lsb();
                if us_occ.contains(blocker_sq) {
                    pinned_bb.set(blocker_sq);
                    pin_ray[blocker_sq as usize] = line(ksq, pinner_sq);
                }
            }
        }

        // Straight pinners
        let candidate_straight_pinners = get_rook_attacks(ksq, Bitboard::EMPTY)
            & (self.pieces[PieceType::Rook.index()] | self.pieces[PieceType::Queen.index()])
            & them_occ;
        for pinner_sq in candidate_straight_pinners {
            let ray = between(ksq, pinner_sq);
            let blockers = ray & occ;
            if blockers.count() == 1 {
                let blocker_sq = blockers.lsb();
                if us_occ.contains(blocker_sq) {
                    pinned_bb.set(blocker_sq);
                    pin_ray[blocker_sq as usize] = line(ksq, pinner_sq);
                }
            }
        }

        // 6. Generate Pawn moves
        let pawns = self.pieces[PieceType::Pawn.index()] & us_occ;
        for from in pawns {
            let ray_mask = if pinned_bb.contains(from) {
                pin_ray[from as usize]
            } else {
                Bitboard::ALL
            };
            let valid_targets = check_mask & ray_mask;

            if us == Color::White {
                let to = from + 8;
                if qn_promos && !occ.contains(to) {
                    if valid_targets.contains(to) {
                        if to >= 56 {
                            moves.push(Move::new(from, to, Move::PROMO_QUEEN));
                            if quiets {
                                moves.push(Move::new(from, to, Move::PROMO_ROOK));
                                moves.push(Move::new(from, to, Move::PROMO_BISHOP));
                            }
                            moves.push(Move::new(from, to, Move::PROMO_KNIGHT));
                        } else if quiets {
                            moves.push(Move::new(from, to, Move::QUIET));
                        }
                    }
                    // Double push
                    if quiets && from / 8 == 1 && !occ.contains(from + 16) && valid_targets.contains(from + 16) {
                        moves.push(Move::new(from, from + 16, Move::DOUBLE_PAWN_PUSH));
                    }
                }
                // Captures
                let caps = if captures { get_pawn_attacks(Color::White, from) & them_occ & valid_targets } else { Bitboard::EMPTY };
                for to in caps {
                    if to >= 56 {
                        moves.push(Move::new(from, to, Move::PROMO_CAP_QUEEN));
                        moves.push(Move::new(from, to, Move::PROMO_CAP_ROOK));
                        moves.push(Move::new(from, to, Move::PROMO_CAP_BISHOP));
                        moves.push(Move::new(from, to, Move::PROMO_CAP_KNIGHT));
                    } else {
                        moves.push(Move::new(from, to, Move::CAPTURE));
                    }
                }
            } else {
                let to = from - 8;
                if qn_promos && !occ.contains(to) {
                    if valid_targets.contains(to) {
                        if to <= 7 {
                            moves.push(Move::new(from, to, Move::PROMO_QUEEN));
                            if quiets {
                                moves.push(Move::new(from, to, Move::PROMO_ROOK));
                                moves.push(Move::new(from, to, Move::PROMO_BISHOP));
                            }
                            moves.push(Move::new(from, to, Move::PROMO_KNIGHT));
                        } else if quiets {
                            moves.push(Move::new(from, to, Move::QUIET));
                        }
                    }
                    // Double push
                    if quiets && from / 8 == 6 && !occ.contains(from - 16) && valid_targets.contains(from - 16) {
                        moves.push(Move::new(from, from - 16, Move::DOUBLE_PAWN_PUSH));
                    }
                }
                // Captures
                let caps = if captures { get_pawn_attacks(Color::Black, from) & them_occ & valid_targets } else { Bitboard::EMPTY };
                for to in caps {
                    if to <= 7 {
                        moves.push(Move::new(from, to, Move::PROMO_CAP_QUEEN));
                        moves.push(Move::new(from, to, Move::PROMO_CAP_ROOK));
                        moves.push(Move::new(from, to, Move::PROMO_CAP_BISHOP));
                        moves.push(Move::new(from, to, Move::PROMO_CAP_KNIGHT));
                    } else {
                        moves.push(Move::new(from, to, Move::CAPTURE));
                    }
                }
            }
        }

        // 7. En Passant
        if let Some(ep_sq) = self.ep_square.filter(|_| captures) {
            let victim_sq = if us == Color::White { ep_sq - 8 } else { ep_sq + 8 };
            let candidate_pawns = get_pawn_attacks(!us, ep_sq) & self.pieces[PieceType::Pawn.index()] & us_occ;

            for from in candidate_pawns {
                // If in check, en passant must either capture the checker (victim_sq) or block the check
                if num_checkers == 1 {
                    let checker_sq = checkers.lsb();
                    if checker_sq != victim_sq && !between(ksq, checker_sq).contains(ep_sq) {
                        continue;
                    }
                }

                // If pawn is pinned, moving to ep_sq must follow the pin ray
                if pinned_bb.contains(from) && !pin_ray[from as usize].contains(ep_sq) {
                    continue;
                }

                // Horizontal and diagonal discovered check check
                let occ_sim = (occ.0 ^ (1u64 << from) ^ (1u64 << victim_sq)) | (1u64 << ep_sq);
                let enemy_straights = (self.pieces[PieceType::Rook.index()] | self.pieces[PieceType::Queen.index()]) & them_occ;
                if (get_rook_attacks(ksq, Bitboard(occ_sim)) & enemy_straights).is_not_empty() {
                    continue;
                }
                let enemy_diags = (self.pieces[PieceType::Bishop.index()] | self.pieces[PieceType::Queen.index()]) & them_occ;
                if (get_bishop_attacks(ksq, Bitboard(occ_sim)) & enemy_diags).is_not_empty() {
                    continue;
                }

                moves.push(Move::new(from, ep_sq, Move::EN_PASSANT));
            }
        }

        // 8. Knights
        let knights = self.pieces[PieceType::Knight.index()] & us_occ;
        for from in knights {
            if pinned_bb.contains(from) {
                continue; // Pinned knight can never move legally
            }
            let targets = get_knight_attacks(from) & piece_targets & check_mask;
            for to in targets {
                if them_occ.contains(to) {
                    moves.push(Move::new(from, to, Move::CAPTURE));
                } else {
                    moves.push(Move::new(from, to, Move::QUIET));
                }
            }
        }

        // 9. Bishops
        let bishops = self.pieces[PieceType::Bishop.index()] & us_occ;
        for from in bishops {
            let ray_mask = if pinned_bb.contains(from) {
                pin_ray[from as usize]
            } else {
                Bitboard::ALL
            };
            let targets = get_bishop_attacks(from, occ) & piece_targets & check_mask & ray_mask;
            for to in targets {
                if them_occ.contains(to) {
                    moves.push(Move::new(from, to, Move::CAPTURE));
                } else {
                    moves.push(Move::new(from, to, Move::QUIET));
                }
            }
        }

        // 10. Rooks
        let rooks = self.pieces[PieceType::Rook.index()] & us_occ;
        for from in rooks {
            let ray_mask = if pinned_bb.contains(from) {
                pin_ray[from as usize]
            } else {
                Bitboard::ALL
            };
            let targets = get_rook_attacks(from, occ) & piece_targets & check_mask & ray_mask;
            for to in targets {
                if them_occ.contains(to) {
                    moves.push(Move::new(from, to, Move::CAPTURE));
                } else {
                    moves.push(Move::new(from, to, Move::QUIET));
                }
            }
        }

        // 11. Queens
        let queens = self.pieces[PieceType::Queen.index()] & us_occ;
        for from in queens {
            let ray_mask = if pinned_bb.contains(from) {
                pin_ray[from as usize]
            } else {
                Bitboard::ALL
            };
            let targets = get_queen_attacks(from, occ) & piece_targets & check_mask & ray_mask;
            for to in targets {
                if them_occ.contains(to) {
                    moves.push(Move::new(from, to, Move::CAPTURE));
                } else {
                    moves.push(Move::new(from, to, Move::QUIET));
                }
            }
        }
    }
}

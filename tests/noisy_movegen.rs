//! The noisy generator (quiescence) must list exactly the captures and queen/knight
//! promotions of the full legal generator, in the same order, and the quick king test must
//! agree with it. Checked on 100k positions from random games, plus promotion-heavy starts.

use aqueval::board::Board;
use aqueval::board::zobrist::SplitMix64;
use aqueval::movegen::types::MoveList;
use aqueval::types::PieceType;

fn check(board: &Board) {
    let mut all = MoveList::new();
    board.generate_legal_moves(&mut all);
    if board.is_in_check() {
        return; // quiescence generates every evasion in check
    }
    let expected: Vec<_> = all
        .as_slice()
        .iter()
        .copied()
        .filter(|m| m.is_capture() || matches!(m.promotion_piece(), Some(PieceType::Queen | PieceType::Knight)))
        .collect();
    let mut noisy = MoveList::new();
    board.generate_noisy_moves(&mut noisy);
    assert_eq!(noisy.as_slice(), expected.as_slice(), "{}", board.to_fen());
    let king_quiet = all.as_slice().iter().any(|m| {
        board.piece_at(m.from_sq()).is_some_and(|p| p.piece_type == PieceType::King) && !m.is_capture() && !m.is_castle()
    });
    assert_eq!(board.king_has_quiet_move(), king_quiet, "{}", board.to_fen());
}

#[test]
fn noisy_moves_match_filtered_legal_moves() {
    let starts = [
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
        "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
    ];
    let mut rng = SplitMix64::new(0xA0E7_5EED);
    let mut checked = 0;
    while checked < 100_000 {
        let mut board = Board::from_fen(starts[(rng.next_u64() % starts.len() as u64) as usize]).unwrap();
        for _ in 0..200 {
            check(&board);
            checked += 1;
            let mut moves = MoveList::new();
            board.generate_legal_moves(&mut moves);
            if moves.is_empty() {
                break;
            }
            board.make_move(moves.as_slice()[(rng.next_u64() % moves.len() as u64) as usize]);
        }
    }
}

#[test]
fn is_legal_matches_the_legal_move_list() {
    // Every legal move passes; moves of the previous position and random 16-bit moves pass
    // exactly when they are in the list.
    use aqueval::movegen::types::Move;
    let mut rng = SplitMix64::new(0x1E6A_15EE);
    let mut checked = 0;
    while checked < 30_000 {
        let mut board = Board::from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1").unwrap();
        let mut prev: Vec<Move> = Vec::new();
        for _ in 0..150 {
            let mut moves = MoveList::new();
            board.generate_legal_moves(&mut moves);
            let legal = moves.as_slice();
            for &m in legal {
                assert!(board.is_legal(m), "{} {}", board.to_fen(), m.to_uci());
            }
            let randoms: Vec<Move> = (0..64).map(|_| Move(rng.next_u64() as u16)).collect();
            for &m in prev.iter().chain(&randoms) {
                assert_eq!(board.is_legal(m), legal.contains(&m), "{} {} flags {}", board.to_fen(), m.to_uci(), m.flags());
            }
            checked += 1;
            if legal.is_empty() {
                break;
            }
            prev = legal.to_vec();
            board.make_move(legal[(rng.next_u64() % legal.len() as u64) as usize]);
        }
    }
}

/// Captures and quiet moves (staged move generation in the main search) split the legal
/// moves by `is_capture`: same moves, same order within each part, none twice, in check too.
fn check_split(board: &Board) {
    let mut all = MoveList::new();
    board.generate_legal_moves(&mut all);
    let (mut caps, mut quiets) = (MoveList::new(), MoveList::new());
    board.generate_captures(&mut caps);
    board.generate_quiet_moves(&mut quiets);
    let want_caps: Vec<_> = all.as_slice().iter().copied().filter(|m| m.is_capture()).collect();
    let want_quiets: Vec<_> = all.as_slice().iter().copied().filter(|m| !m.is_capture()).collect();
    assert_eq!(caps.as_slice(), want_caps.as_slice(), "{}", board.to_fen());
    assert_eq!(quiets.as_slice(), want_quiets.as_slice(), "{}", board.to_fen());
    let mut seen: Vec<u16> = all.as_slice().iter().map(|m| m.0).collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), all.len(), "duplicate move in {}", board.to_fen());
}

#[test]
fn captures_and_quiets_split_the_legal_moves() {
    let starts = [
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
        "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
        "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
        "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8",
        "8/8/8/2k5/3Pp3/8/8/4K2R b K d3 0 1",
    ];
    let mut rng = SplitMix64::new(0x57A6_ED00);
    let mut checked = 0;
    while checked < 100_000 {
        let mut board = Board::from_fen(starts[(rng.next_u64() % starts.len() as u64) as usize]).unwrap();
        for _ in 0..200 {
            check_split(&board);
            checked += 1;
            let mut moves = MoveList::new();
            board.generate_legal_moves(&mut moves);
            if moves.is_empty() {
                break;
            }
            board.make_move(moves.as_slice()[(rng.next_u64() % moves.len() as u64) as usize]);
        }
    }
}

#[test]
fn gives_check_matches_making_the_move() {
    // Random games, with starts for castling into check, en passant and promotions; every kind
    // of move must come up both with and without check.
    let starts = [
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
        "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
        "5k2/8/8/8/8/8/8/4K2R w K - 0 1",
        "3k4/8/8/8/8/8/8/R3K3 w Q - 0 1",
        "8/8/8/8/k2Pp2q/8/8/3K4 b - d3 0 1",
        "8/8/8/1k1pP2R/8/8/8/4K3 w - d6 0 1",
    ];
    let mut rng = SplitMix64::new(0xC4EC_C000);
    let mut seen = [[0u32; 2]; 16];
    let mut checked = 0;
    while checked < 50_000 {
        let mut board = Board::from_fen(starts[(rng.next_u64() % starts.len() as u64) as usize]).unwrap();
        for _ in 0..150 {
            let mut moves = MoveList::new();
            board.generate_legal_moves(&mut moves);
            let info = board.check_info();
            for &m in moves.as_slice() {
                let direct = board.gives_check(&info, m);
                let undo = board.make_move(m);
                let check = board.is_in_check();
                board.unmake_move(m, &undo);
                assert_eq!(direct, check, "{} {}", board.to_fen(), m.to_uci());
                seen[m.flags() as usize][check as usize] += 1;
            }
            checked += 1;
            if moves.is_empty() {
                break;
            }
            board.make_move(moves.as_slice()[(rng.next_u64() % moves.len() as u64) as usize]);
        }
    }
    use aqueval::movegen::types::Move;
    for flags in [Move::QUIET, Move::DOUBLE_PAWN_PUSH, Move::KING_CASTLE, Move::QUEEN_CASTLE, Move::CAPTURE, Move::EN_PASSANT, Move::PROMO_QUEEN, Move::PROMO_CAP_KNIGHT] {
        assert!(seen[flags as usize].iter().all(|&n| n > 0), "flags {flags}: {:?}", seen[flags as usize]);
    }
}

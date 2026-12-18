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

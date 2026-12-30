//! NNUE evaluation: a (768 → HIDDEN)x2 → 1 perspective network with SCReLU, run on
//! quantised integers. See docs/NNUE.md for the architecture and the net file layout.

pub(crate) mod simd;
mod state;

pub use state::NnueState;

use std::sync::{Arc, LazyLock, RwLock};

use crate::types::{Color, Piece};

/// Input features: 2 colours (own / enemy) × 6 piece types × 64 squares.
pub const INPUTS: usize = 768;
/// (Hidden neurons per perspective, king zones), taken from the embedded net's size by build.rs.
const SHAPE: (usize, usize) = include!(concat!(env!("OUT_DIR"), "/nnue_shape.rs"));
pub const HIDDEN: usize = SHAPE.0;
/// Sets of feature weights; the own king's square chooses one (see `Network::view`).
pub const ZONES: usize = SHAPE.1;
/// Rows from one set to the next: a power of two above INPUTS, so a view is one xor (the rows between stay unused).
const STRIDE: usize = 1024;
/// Quantisation of the feature transformer (weights and bias) and of the clipped activation.
pub const QA: i32 = 255;
/// Quantisation of the output weights.
pub const QB: i32 = 64;
/// Network output × SCALE = centipawns (the trainer fits sigmoid(cp / SCALE)).
pub const SCALE: i32 = 400;
/// NNUE scores are clamped to stay clear of mate scores.
pub const MAX_EVAL: i32 = 20_000;

// The AVX2 output layer sums HIDDEN / 8 products of at most 2·255²·128 per i32 lane.
const _: () = assert!(HIDDEN & 15 == 0 && HIDDEN <= 1024);

/// One perspective's hidden layer (or a row of weights with the same shape).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(64))]
pub struct Accumulator {
    pub vals: [i16; HIDDEN],
}

impl Accumulator {
    pub const ZERO: Accumulator = Accumulator { vals: [0; HIDDEN] };
}

/// Quantised network. Field order and types follow the net file exactly.
#[repr(C)]
pub struct Network {
    /// Feature transformer, one row of HIDDEN weights per input feature (× QA), a set every STRIDE rows.
    pub feature_weights: [Accumulator; (ZONES - 1) * STRIDE + INPUTS],
    /// Feature transformer bias (× QA).
    pub feature_bias: Accumulator,
    /// Output weights: [0] for the side to move's accumulator, [1] for the other side's (× QB).
    pub output_weights: [Accumulator; 2],
    /// Output bias (× QA·QB).
    pub output_bias: i16,
    /// Every output weight is within ±128, so the AVX2 path may multiply in i16.
    small_output_weights: bool,
    /// Trained with mirrored inputs: a view whose own king stands on files e-h is flipped left to right, so the
    /// own king always stands on files a-d and every position also teaches its mirror image.
    mirrored: bool,
}

/// Bytes of the net data before padding: all i16, little-endian.
pub const NET_BYTES: usize = 2 * (ZONES * INPUTS * HIDDEN + HIDDEN + 2 * HIDDEN + 1);
/// bullet pads `quantised.bin` to a multiple of 64 bytes.
pub const NET_BYTES_PADDED: usize = NET_BYTES.div_ceil(64) * 64;

/// Index of the feature for `piece` on `sq`, seen from `perspective`, not mirrored and in the first set (see `Network::view`): own pieces
/// first, then enemy pieces, each P N B R Q K × 64 squares; Black's view is mirrored vertically so that
/// both sides see their own pieces moving "up" the board.
#[inline(always)]
pub fn feature_index(perspective: Color, piece: Piece, sq: u8) -> usize {
    let enemy = (piece.color != perspective) as usize;
    let rel_sq = (if perspective == Color::White { sq } else { sq ^ 56 }) as usize;
    enemy * 384 + piece.piece_type.index() * 64 + rel_sq
}

impl Network {
    /// Parses a net file. Accepts the exact size or bullet's 64-byte padded size. The padding must be zero;
    /// only in a net with mirrored inputs, which is just as large, its last byte is 1.
    pub fn from_bytes(bytes: &[u8]) -> Result<Box<Network>, String> {
        if bytes.len() != NET_BYTES && bytes.len() != NET_BYTES_PADDED {
            return Err(format!(
                "net file has {} bytes, expected {} or {} for a ({}x768 -> {})x2 -> 1 net",
                bytes.len(),
                NET_BYTES,
                NET_BYTES_PADDED,
                ZONES,
                HIDDEN
            ));
        }
        let mirrored = match &bytes[NET_BYTES..] {
            [zeros @ .., 1] if ZONES == 1 && zeros.iter().all(|&b| b == 0) => true,
            padding if padding.iter().all(|&b| b == 0) => ZONES > 1,
            _ => return Err("net of an unknown shape: unexpected bytes after the last weight".into()),
        };
        // SAFETY: Network is integers and bools only; all-zero is a valid value (false).
        let mut net: Box<Network> = unsafe { Box::new_zeroed().assume_init() };
        let mut words = bytes[..NET_BYTES]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| i16::from_le_bytes(b));
        let mut fill = |acc: &mut Accumulator| {
            for v in acc.vals.iter_mut() {
                *v = words.next().expect("size checked above");
            }
        };
        for set in net.feature_weights.chunks_mut(STRIDE) {
            set[..INPUTS].iter_mut().for_each(&mut fill);
        }
        fill(&mut net.feature_bias);
        for row in net.output_weights.iter_mut() {
            fill(row);
        }
        net.output_bias = words.next().expect("size checked above");
        net.small_output_weights = net
            .output_weights
            .iter()
            .all(|row| row.vals.iter().all(|w| (-128..=128).contains(w)));
        net.mirrored = mirrored;
        Ok(net)
    }

    pub fn from_file(path: &str) -> Result<Box<Network>, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
        Self::from_bytes(&bytes)
    }

    /// Serialises the net in the file layout, padded only if it is mirrored. Used by tests and tools.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(NET_BYTES);
        let rows = self
            .feature_weights
            .chunks(STRIDE)
            .flat_map(|set| &set[..INPUTS])
            .chain([&self.feature_bias])
            .chain(self.output_weights.iter());
        for row in rows {
            for v in row.vals {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out.extend_from_slice(&self.output_bias.to_le_bytes());
        if self.mirrored && ZONES == 1 {
            out.resize(NET_BYTES_PADDED, 0);
            out[NET_BYTES_PADDED - 1] = 1;
        }
        out
    }

    /// How `side` sees the board with its king on `king`; xor it to a `feature_index`. 7 if the view is flipped left to
    /// right, plus STRIDE times the king's zone, all seen from the own side: a1/b1, c1/d1, second rank, further up.
    #[inline(always)]
    pub fn view(&self, side: Color, king: u8) -> u16 {
        let flip = if self.mirrored && king & 4 != 0 { 7 } else { 0 };
        if ZONES == 1 {
            return flip;
        }
        let king = if side == Color::White { king } else { king ^ 56 } ^ flip as u8;
        let zone = if king < 8 { king / 2 } else if king < 16 { 2 } else { 3 };
        zone as u16 * STRIDE as u16 + flip
    }

    /// Accumulator for one perspective computed from scratch.
    pub fn refresh(&self, board: &crate::board::Board, perspective: Color) -> Accumulator {
        let mut acc = self.feature_bias;
        let view = self.view(perspective, board.king_square(perspective)) as usize;
        let mut occ = board.occupied();
        while occ.is_not_empty() {
            let sq = occ.pop_lsb();
            let piece = board.piece_at(sq).expect("occupied square has a piece");
            let row = &self.feature_weights[feature_index(perspective, piece, sq) ^ view];
            for (a, w) in acc.vals.iter_mut().zip(row.vals) {
                *a = a.wrapping_add(w);
            }
        }
        acc
    }

    /// Output in centipawns from the side to move's view, given its accumulator (`us`) and
    /// the other side's (`them`).
    #[inline]
    pub fn output(&self, us: &Accumulator, them: &Accumulator, avx2: bool) -> i32 {
        let dot = |acc: &Accumulator, w: &Accumulator| -> i64 {
            #[cfg(target_arch = "x86_64")]
            if avx2 && self.small_output_weights {
                // SAFETY: `avx2` is only true when the CPU supports AVX2 (see `simd::has_avx2`).
                return unsafe { simd::screlu_dot_avx2(acc, w) };
            }
            #[cfg(target_arch = "aarch64")]
            if self.small_output_weights {
                return simd::screlu_dot_neon(acc, w);
            }
            let _ = avx2;
            simd::screlu_dot_scalar(acc, w)
        };
        // Sum is in units of QA²·QB; one QA goes away here, the other with the final division.
        let sum = dot(us, &self.output_weights[0]) + dot(them, &self.output_weights[1]);
        let out = sum / QA as i64 + self.output_bias as i64;
        let cp = out * SCALE as i64 / (QA * QB) as i64;
        cp.clamp(-MAX_EVAL as i64, MAX_EVAL as i64) as i32
    }

    /// Full evaluation from scratch (no incremental state). Reference for tests and `eval`.
    pub fn evaluate_from_scratch(&self, board: &crate::board::Board) -> i32 {
        let stm = board.side_to_move;
        self.output(&self.refresh(board, stm), &self.refresh(board, !stm), false)
    }
}

// ---- active net, shared by every search ----

/// Net compiled into the binary (see build.rs).
static EMBEDDED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/embedded.nnue"));
static ACTIVE: LazyLock<RwLock<Arc<Network>>> = LazyLock::new(|| RwLock::new(embedded()));

fn embedded() -> Arc<Network> {
    Arc::from(Network::from_bytes(EMBEDDED).expect("embedded net"))
}

/// The net the search uses.
pub fn active() -> Arc<Network> {
    ACTIVE.read().unwrap().clone()
}

/// Loads `path` as the active net (`<embedded>` or an empty path selects the embedded net).
pub fn load_eval_file(path: &str) -> Result<(), String> {
    let net = if path.is_empty() || path == "<embedded>" { embedded() } else { Arc::from(Network::from_file(path)?) };
    *ACTIVE.write().unwrap() = net;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::board::zobrist::SplitMix64;
    use crate::board::Board;
    use crate::types::PieceType;

    /// Random net with weights in the ranges a trained net has.
    pub(crate) fn random_net(seed: u64) -> Box<Network> {
        let mut rng = SplitMix64::new(seed);
        let mut r = |m: i64| (rng.next_u64() % (2 * m as u64 + 1)) as i64 - m;
        let mut bytes = Vec::with_capacity(NET_BYTES);
        let mut push = |v: i64| bytes.extend_from_slice(&(v as i16).to_le_bytes());
        for _ in 0..ZONES * INPUTS * HIDDEN {
            push(r(120));
        }
        for _ in 0..HIDDEN {
            push(r(200));
        }
        for _ in 0..2 * HIDDEN {
            push(r(127));
        }
        push(r(5000));
        Network::from_bytes(&bytes).unwrap()
    }

    /// The same net, read as one with mirrored inputs.
    pub(crate) fn mirrored_net(seed: u64) -> Box<Network> {
        let mut net = random_net(seed);
        net.mirrored = true;
        net
    }

    /// Straightforward float-free reference of the forward pass, independent of `output`.
    fn reference_eval(net: &Network, board: &Board) -> i32 {
        let stm = board.side_to_move;
        let mut sum: i64 = 0;
        for (k, persp) in [stm, !stm].into_iter().enumerate() {
            // Files counted from the king's side of the board and the king's zone, written out independently of `Network::view`.
            let king = (0..64u8).find(|&sq| board.piece_at(sq) == Some(Piece::new(persp, PieceType::King))).unwrap();
            let seen = |sq: u8| if net.mirrored && king % 8 >= 4 { sq / 8 * 8 + 7 - sq % 8 } else { sq };
            let rank = if persp == Color::White { king / 8 } else { 7 - king / 8 };
            let set = match (ZONES, rank, seen(king) % 8) {
                (1, ..) | (_, 0, 0 | 1) => 0,
                (_, 0, _) => 1,
                (_, 1, _) => 2,
                _ => 3,
            };
            for h in 0..HIDDEN {
                let mut a = net.feature_bias.vals[h] as i64;
                for sq in 0..64u8 {
                    if let Some(p) = board.piece_at(sq) {
                        a += net.feature_weights[STRIDE * set + feature_index(persp, p, seen(sq))].vals[h] as i64;
                    }
                }
                let c = a.clamp(0, QA as i64);
                sum += c * c * net.output_weights[k].vals[h] as i64;
            }
        }
        let out = sum / QA as i64 + net.output_bias as i64;
        (out * SCALE as i64 / (QA * QB) as i64).clamp(-MAX_EVAL as i64, MAX_EVAL as i64) as i32
    }

    #[test]
    fn feature_index_layout() {
        let wp = Piece::new(Color::White, PieceType::Pawn);
        let bk = Piece::new(Color::Black, PieceType::King);
        // e2 pawn: own pawn on e2 for White, enemy pawn on e7 for Black.
        assert_eq!(feature_index(Color::White, wp, 12), 12);
        assert_eq!(feature_index(Color::Black, wp, 12), 384 + 52);
        // e8 king: enemy king on e8 for White, own king on e1 for Black.
        assert_eq!(feature_index(Color::White, bk, 60), 384 + 5 * 64 + 60);
        assert_eq!(feature_index(Color::Black, bk, 60), 5 * 64 + 4);
    }

    #[test]
    fn file_roundtrip_and_size_checks() {
        let net = random_net(1);
        let bytes = net.to_bytes();
        assert_eq!(bytes.len(), NET_BYTES);
        assert_eq!(Network::from_bytes(&bytes).unwrap().to_bytes(), bytes);
        let mut padded = bytes.clone();
        padded.resize(NET_BYTES_PADDED, 0);
        assert_eq!(Network::from_bytes(&padded).unwrap().to_bytes(), bytes);
        assert!(Network::from_bytes(&bytes[..bytes.len() - 2]).is_err());
        *padded.last_mut().unwrap() = 1;
        if ZONES == 1 {
            let mirrored = Network::from_bytes(&padded).unwrap();
            assert!(mirrored.mirrored && !net.mirrored);
            assert_eq!(mirrored.to_bytes(), padded);
        } else {
            assert!(Network::from_bytes(&padded).is_err(), "nets with zones need no mark");
        }
        *padded.last_mut().unwrap() = 2;
        assert!(Network::from_bytes(&padded).is_err(), "marked as another shape");
        padded[NET_BYTES..].copy_from_slice(&[1; NET_BYTES_PADDED - NET_BYTES]);
        assert!(Network::from_bytes(&padded).is_err(), "not a mark");
    }

    #[test]
    fn output_matches_reference() {
        for (net, fen) in [random_net(7), mirrored_net(7)].iter().flat_map(|net| {
            [
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
                "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R b KQkq - 0 1",
                "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
            ]
            .map(|fen| (net, fen))
        }) {
            let board = Board::from_fen(fen).unwrap();
            let expected = reference_eval(net, &board);
            assert_eq!(net.evaluate_from_scratch(&board), expected, "{fen}");
            let stm = board.side_to_move;
            let (us, them) = (net.refresh(&board, stm), net.refresh(&board, !stm));
            assert_eq!(net.output(&us, &them, simd::has_avx2()), expected, "{fen} (simd)");
        }
    }

    #[test]
    fn colour_flipped_position_evaluates_the_same() {
        // Perspective features make the eval exactly symmetric under a colour flip.
        for net in [random_net(3), mirrored_net(3)] {
            let a = Board::from_fen("r1bqkb1r/pppp1ppp/2n2n2/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4").unwrap();
            let b = Board::from_fen("rnbqk2r/pppp1ppp/5n2/2b1p3/4P3/2N2N2/PPPP1PPP/R1BQKB1R b KQkq - 4 4").unwrap();
            assert_eq!(net.evaluate_from_scratch(&a), net.evaluate_from_scratch(&b));
        }
    }

    #[test]
    fn mirrored_position_evaluates_the_same() {
        let (net, plain) = (mirrored_net(4), random_net(4));
        let a = Board::from_fen("r4rk1/1pp2ppp/p1n5/3q4/8/2P2N2/PP3PPP/R2Q1RK1 w - - 0 1").unwrap();
        let b = Board::from_fen("1kr4r/ppp2pp1/5n1p/4q3/8/2N2P2/PPP3PP/1KR1Q2R w - - 0 1").unwrap();
        assert_eq!(net.evaluate_from_scratch(&a), net.evaluate_from_scratch(&b));
        assert_eq!(ZONES > 1, plain.evaluate_from_scratch(&a) == plain.evaluate_from_scratch(&b), "nets with zones are always mirrored");
    }
}

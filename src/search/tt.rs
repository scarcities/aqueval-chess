use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::movegen::types::Move;
use crate::search::MATE_THRESHOLD;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    Exact,
    Lower,
    Upper,
}

#[derive(Clone, Copy, Debug)]
pub struct TtEntry {
    pub mv: Move,
    pub score: i16,
    pub depth: i8,
    pub bound: Bound,
    pub age: u8,
    /// Static eval before the correction history, so a hit saves the net; None in check or out of range.
    pub eval: Option<i32>,
    /// The position was in a principal variation.
    pub pv: bool,
}

/// Evals of this size and beyond are not kept (14 bits); -EVAL_LIMIT stands for none.
const EVAL_LIMIT: i32 = 8192;

impl TtEntry {
    /// Bits 0-15 move, 16-31 score, 32-39 depth + 1, 40-41 bound, 42-48 age, 49 pv, 50-63 eval. 0 is an
    /// empty slot.
    fn pack(self) -> u64 {
        let eval = self.eval.filter(|e| e.abs() < EVAL_LIMIT).unwrap_or(-EVAL_LIMIT);
        self.mv.0 as u64
            | (self.score as u16 as u64) << 16
            | (self.depth as u64 + 1) << 32
            | (self.bound as u64) << 40
            | (self.age as u64 & 127) << 42
            | (self.pv as u64) << 49
            | (eval as u64) << 50
    }

    #[inline(always)]
    fn unpack(data: u64) -> Self {
        Self {
            mv: Move(data as u16),
            score: (data >> 16) as i16,
            depth: ((data >> 32) as u8).wrapping_sub(1) as i8,
            bound: match (data >> 40) & 3 {
                0 => Bound::Exact,
                1 => Bound::Lower,
                _ => Bound::Upper,
            },
            age: (data >> 42) as u8 & 127,
            pv: data >> 49 & 1 == 1,
            eval: Some((data as i64 >> 50) as i32).filter(|&e| e != -EVAL_LIMIT),
        }
    }
}

const BUCKET: usize = 4;
/// An entry loses this many plies of depth per search since it was written, when a slot is needed.
const AGE_PLIES: i32 = 8;

/// One entry, shared by all search threads without locks. The first word is key ^ data: if two
/// threads write at once and the words do not belong together, no key matches the slot any more.
#[derive(Default)]
struct Slot {
    check: AtomicU64,
    data: AtomicU64,
}

impl Slot {
    #[inline(always)]
    fn load(&self) -> (u64, u64) {
        let data = self.data.load(Relaxed);
        (self.check.load(Relaxed) ^ data, data)
    }
}

/// One cache line. A new position takes the slot with the least depth, older searches counting less.
#[derive(Default)]
#[repr(C, align(64))]
struct Bucket([Slot; BUCKET]);

/// Bucketed transposition table, allocated once per `Hash` setting (never in the search).
pub struct TranspositionTable {
    buckets: Vec<Bucket>,
    age: u8,
    /// Move-ordering and correction tables of the last search, one per thread, kept with the TT so
    /// they live exactly as long as one game's hash (cleared by `clear`, fresh per datagen game and bench).
    pub(crate) heur: Vec<Box<crate::search::Heuristics>>,
}

impl TranspositionTable {
    pub fn new(mb: usize) -> Self {
        let len = (mb.max(1) * 1024 * 1024 / std::mem::size_of::<Bucket>()).max(1);
        Self {
            buckets: (0..len).map(|_| Bucket::default()).collect(),
            age: 0,
            heur: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.buckets.fill_with(Bucket::default);
        self.age = 0;
        self.heur.clear();
    }

    /// Called once per `go`, so entries from earlier moves lose replacement priority.
    pub fn new_search(&mut self) {
        self.age = (self.age + 1) & 127;
    }

    #[inline(always)]
    fn index(&self, key: u64) -> usize {
        ((key as u128 * self.buckets.len() as u128) >> 64) as usize
    }

    /// Starts loading the bucket of `key` into the cache, so the child's probe right after a
    /// move does not stall on main memory (the TT probe was ~12 % of bench time).
    #[inline(always)]
    pub fn prefetch(&self, key: u64) {
        crate::nnue::simd::prefetch(self.buckets.as_ptr().wrapping_add(self.index(key)));
    }

    #[inline(always)]
    pub fn probe(&self, key: u64, ply: usize) -> Option<TtEntry> {
        let b = &self.buckets[self.index(key)].0;
        let (_, data) = b.iter().map(Slot::load).find(|&(k, data)| k == key && data != 0)?;
        let e = TtEntry::unpack(data);
        Some(TtEntry { score: score_from_tt(e.score as i32, ply) as i16, ..e })
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)] // the entry's fields plus the node's ply
    pub fn store(&self, key: u64, mv: Move, score: i32, depth: i32, bound: Bound, ply: usize, eval: Option<i32>, pv: bool) {
        let age = self.age;
        let b = &self.buckets[self.index(key)].0;
        let slots: [_; BUCKET] = std::array::from_fn(|i| b[i].load());
        let hit = slots.iter().position(|&(k, data)| k == key && data != 0);
        let worth = |data: u64| {
            let e = TtEntry::unpack(data);
            if data == 0 { i32::MIN } else { e.depth as i32 - AGE_PLIES * (age.wrapping_sub(e.age) & 127) as i32 }
        };
        let slot = hit.unwrap_or_else(|| (0..BUCKET).min_by_key(|&i| worth(slots[i].1)).unwrap());
        let old = TtEntry::unpack(slots[slot].1);
        let same = hit.is_some();
        // Keep an entry of the same position and search that is more than three plies deeper, unless
        // the new one is exact (from the main search: a qsearch score is no substitute for a deep
        // one, exact or not).
        if same && old.age == age && depth + 3 < old.depth as i32 && (bound != Bound::Exact || depth == 0) {
            return;
        }
        let data = TtEntry {
            // Keep the old best move when this search found none (fail-low).
            mv: if mv == Move::NULL && same { old.mv } else { mv },
            score: score_to_tt(score, ply) as i16,
            depth: depth.clamp(0, 127) as i8,
            bound,
            age,
            eval,
            pv,
        }
        .pack();
        b[slot].data.store(data, Relaxed);
        b[slot].check.store(key ^ data, Relaxed);
    }

    /// Per-mille of slots written by the current search (UCI `hashfull`).
    pub fn hashfull(&self) -> u64 {
        let n = self.buckets.len().min(500);
        let used = self.buckets[..n].iter().flat_map(|b| b.0.iter()).filter(|s| { let d = s.data.load(Relaxed); d != 0 && TtEntry::unpack(d).age == self.age }).count();
        (used * 1000 / (n * BUCKET)) as u64
    }
}

// Mate scores are stored relative to the node, not the root, so they stay valid at other plies.
fn score_to_tt(score: i32, ply: usize) -> i32 {
    if score > MATE_THRESHOLD {
        score + ply as i32
    } else if score < -MATE_THRESHOLD {
        score - ply as i32
    } else {
        score
    }
}

fn score_from_tt(score: i32, ply: usize) -> i32 {
    if score > MATE_THRESHOLD {
        score - ply as i32
    } else if score < -MATE_THRESHOLD {
        score + ply as i32
    } else {
        score
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_store_probe_and_mate_adjust() {
        let mut tt = TranspositionTable::new(1);
        let m = Move::new(12, 28, Move::DOUBLE_PAWN_PUSH);
        tt.store(42, m, 29_990, 5, Bound::Exact, 4, None, false);
        let e = tt.probe(42, 2).unwrap();
        assert_eq!((e.mv, e.depth, e.bound), (m, 5, Bound::Exact));
        // Mate in 10 plies from ply 4 is mate in 12 plies seen from ply 2.
        assert_eq!(e.score as i32, 29_990 + 2);
        assert!(tt.probe(43, 0).is_none());
        tt.clear();
        assert!(tt.probe(42, 0).is_none());
    }

    #[test]
    fn test_pack_roundtrip() {
        for (score, depth, bound, age, eval) in [
            (-29_999, 0, Bound::Upper, 127, Some(-8191)),
            (0, 127, Bound::Exact, 0, None),
            (31_000, 1, Bound::Lower, 7, Some(8191)),
            (-1, 5, Bound::Upper, 64, Some(-1)),
        ] {
            let e = TtEntry { mv: Move(0xBEEF), score, depth, bound, age, eval, pv: age & 1 == 1 };
            let u = TtEntry::unpack(e.pack());
            assert_eq!((u.mv, u.score, u.depth, u.bound, u.age, u.eval, u.pv), (e.mv, score, depth, bound, age, eval, e.pv));
            assert_ne!(e.pack(), 0);
        }
        // Out of range: kept as no eval, never as a wrong one.
        let e = TtEntry { mv: Move(1), score: 0, depth: 1, bound: Bound::Exact, age: 0, eval: Some(8192), pv: false };
        assert_eq!(TtEntry::unpack(e.pack()).eval, None);
        assert_eq!(TtEntry::unpack(0).depth, -1);
    }

    #[test]
    fn test_mixed_words_are_no_entry() {
        // Two threads writing the same slot at once can leave the words of different entries.
        let tt = TranspositionTable::new(1);
        tt.store(1, Move(7), 50, 9, Bound::Exact, 0, None, false);
        tt.store(2, Move(8), 60, 10, Bound::Exact, 0, None, false);
        let b = &tt.buckets[0].0;
        b[0].data.store(b[1].data.load(Relaxed), Relaxed);
        assert!(tt.probe(1, 0).is_none() && tt.probe(2, 0).is_some());
    }

    #[test]
    fn test_bucket_keeps_deep_entries() {
        assert_eq!(std::mem::size_of::<Bucket>(), 64);
        let mut tt = TranspositionTable::new(1);
        // Small keys all map to bucket 0 (index is the high half of key * len).
        let key = |k: u64| k + 1;
        for k in 0..3 {
            tt.store(key(k), Move::NULL, 0, 20 + k as i32, Bound::Exact, 0, None, false);
        }
        // Shallow entries of other positions (qsearch) take turns in the last slot.
        for k in 3..10 {
            tt.store(key(k), Move::NULL, 0, 0, Bound::Upper, 0, None, false);
        }
        for (k, depth) in [(0, Some(20)), (1, Some(21)), (2, Some(22)), (8, None), (9, Some(0))] {
            assert_eq!(tt.probe(key(k), 0).map(|e| e.depth), depth);
        }
        // Three searches later the deep entries are worth less than new shallow ones.
        (0..3).for_each(|_| tt.new_search());
        for k in 10..14 {
            tt.store(key(k), Move::NULL, 0, 1, Bound::Exact, 0, None, false);
        }
        assert!((0..10).all(|k| tt.probe(key(k), 0).is_none()));
    }

    #[test]
    fn test_qsearch_exact_keeps_deep_entry() {
        let tt = TranspositionTable::new(1);
        let m = Move::new(12, 28, Move::DOUBLE_PAWN_PUSH);
        tt.store(42, m, 50, 9, Bound::Lower, 0, None, false);
        tt.store(42, Move::NULL, 10, 0, Bound::Exact, 0, None, false);
        assert_eq!(tt.probe(42, 0).unwrap().depth, 9);
        // An exact main-search score still replaces it.
        tt.store(42, m, 20, 3, Bound::Exact, 0, None, false);
        assert_eq!(tt.probe(42, 0).unwrap().depth, 3);
    }
}

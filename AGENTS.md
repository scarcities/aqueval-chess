# AGENTS.md — aqueval chess

Living document for anyone (human or agent) working on aqueval chess, an original UCI chess engine in Rust.
Reference machine: 6 cores / 12 threads, AVX2, no AVX-512, slow (microcoded) PEXT, 32 GB RAM.

## Architecture

| Module | What it does |
|---|---|
| `src/types.rs` | `Square` (LERF, A1=0), `Color`, `PieceType`, `Piece`, `Bitboard` (`u64` wrapper) |
| `src/board/` | `Board` with piece/colour bitboards, FEN parse/serialise with validation, Zobrist (SplitMix64 keys), make/unmake with `UndoState`, hash history for repetition, halfmove clock |
| `src/movegen/` | Fancy magic bitboards (embedded constants), step attacks, 16-bit `Move`, stack `MoveList` (`[Move; 256]`), strictly legal generation via check masks and pin rays |
| `src/perft/` | Perft with and without bulk counting, divide, the six standard positions |
| `src/search/` | Iterative deepening, PVS with aspiration windows, TT, quiescence with SEE, pruning/reductions/extensions (see README.md and the SPRT log), history tables, correction history, time management (`time.rs`) |
| `src/uci/` | UCI loop; search runs on its own thread so `stop`/`isready` stay responsive; `go perft N` prints divide |
| `src/bench/` | Searches the six standard positions to depth 11; total nodes = bench signature |
| `src/nnue/` | NNUE: (768 → 256)x2 → 1 SCReLU net, loader (bullet quantised.bin layout), lazy accumulator stack, AVX2 kernels picked at run time. On by default (`nnue` feature, net from `nets/` embedded by build.rs); scalar fallback without AVX2; see docs/NNUE.md |
| `src/search/evaluator.rs` | All make/unmake and static evals in the search go through `Evaluator` (HCE in the default build, NNUE accumulators in nnue builds) |
| `src/datagen/` | `aqueval datagen`: self-play training data, `<FEN> \| <cp> \| <result>` per line |
| `scripts/nnue/train.py` | aqueval chess's own NNUE trainer (PyTorch, CPU or CUDA), data packing, exact integer eval for cross-checks |
| `tests/` | Perft suites, movegen edge cases, 10k-position shakmaty cross-check, UCI subprocess tests, bench regression |
| `harness/` | External perft harness that tests the shipped binary over UCI (see `harness/README.md`) |

Invariants: no floating point in the search or eval (bench = cross-platform checksum; LMR uses the integer table in `src/search/lmr.rs`); no heap allocation in movegen, make/unmake or search recursion; `shakmaty` is a dev-dependency only (R1). Search code makes and unmakes moves and evaluates only through `ctx.eval` (`Evaluator`), so NNUE accumulators stay in step.

## Current status

- **Elo estimate (vs limited Stockfish):** ~3120, estimate against Stockfish 17 with UCI_Elo 3190 at 60+0.6 over 1000 games, not an official rating (2026-11-08, v1.1 = main `bb52cdb`: NNUE gen-1 and the new time management, on the reference machine, concurrency 10; 0 crashes, time losses or illegal moves). Earlier: ~2980 (2026-11-05, v1.0 = main `9cc1e5f`, vs UCI_Elo 2900 on a cloud server with 16 dedicated vCPUs), ~2875 (2026-10-26, NNUE gen-0 before the Phase 3 search changes), ~2560 (2026-10-23, handcrafted eval after docs/ROADMAP.md Phase 1). Approximation against Stockfish 17 with `UCI_LimitStrength`, not a CCRL rating; SF's Elo scale is calibrated at longer time controls, so levels disagree somewhat (here by ~70).

  | Date | Opponent | TC | Games | Score | Elo diff | Implied aqueval chess Elo |
  |---|---|---|---|---|---|---|
  | 2026-11-08 | SF 17, UCI_Elo 3190 (v1.1, `bb52cdb`) | 60+0.6 | 1000 | 400.0 (40.0 %) | −70 ± 15 | ~3119 |
  | 2026-11-05 | SF 17, UCI_Elo 2900 (v1.0, `9cc1e5f`) | 60+0.6 | 1000 | 613.5 (61.4 %) | +80 ± 18 | ~2980 |
  | 2026-10-26 | SF 17, UCI_Elo 2600 (NNUE gen-0 build) | 10+0.1 | 200 | 163.0 (81.5 %) | +258 ± 57 | ~2857 |
  | 2026-10-26 | SF 17, UCI_Elo 2900 (NNUE gen-0 build) | 10+0.1 | 200 | 97.5 (48.8 %) | −9 ± 35 | ~2891 |
  | 2026-10-23 | SF 17, UCI_Elo 2300 | 10+0.1 | 200 | 157.0 (78.5 %) | +225 ± 56 | ~2524 |
  | 2026-10-23 | SF 17, UCI_Elo 2600 | 10+0.1 | 200 | 99.0 (49.5 %) | −3 ± 45 | ~2596 |
  | 2026-10-19 | SF 17, UCI_Elo 2300 | 10+0.1 | 200 | 130.5 (65.3 %) | +109 ± 47 | ~2409 |
  | 2026-10-19 | SF 17, UCI_Elo 2600 | 10+0.1 | 200 | 59.0 (29.5 %) | −151 ± 50 | ~2448 |
  | 2026-10-17 | SF 17, UCI_Elo 2000 | 10+0.1 | 200 | 110.5 (55.3 %) | +37 ± 46 | ~2036 |
  | 2026-10-17 | SF 17, UCI_Elo 2300 | 10+0.1 | 200 | 86.5 (43.3 %) | −47 ± 44 | ~2252 |

  NNUE gen-0 rows (gen-0 net, measured just before it became the default build): ~2875; probes 2600: 82.5 %, 2900: 42.5 %, 3190: 17.5 %. 2026-10-23 levels picked from 20-game probes (2600: 47.5 %, 2900: 10 %, 3190: 10 %). 2026-10-19 rows: ~2430. 2026-10-17 rows: after steps 1–4 only (~2150). Rerun: `scripts/elo_gauntlet.sh` with `LEVELS="2300 2600"`.
- **Bench signature:** 240761 (default build, NNUE gen-1, since cut-node LMR 2026-12-15); 497765 with `--no-default-features` (handcrafted eval)
- **Perft 6 startpos:** see CHANGELOG.md for nps (bulk and non-bulk).
- **Roadmap:** docs/ROADMAP.md (integration plan). Phase 1 (search, steps 1.0–1.7) done 2026-10-23: all merged except TT buckets (1.2, H0 twice). Phase 2 NNUE gen-0: datagen 2026-10-23 07:48 → 2026-10-24 02:08 (87.3 M positions), training 40 epochs (paused 2026-10-24 09:02 → 2026-10-26 14:53, resumed from the epoch-22 checkpoint after a reboot), SPRT vs HCE H1 2026-10-26. NNUE gen-0 became the default build 2026-10-26 (2.4); next: Phase 3 of docs/ROADMAP.md.

## Ideas tried

| Idea | Result |
|---|---|
| Fancy magics vs PEXT for sliders | Magics chosen: PEXT is microcoded (~18 cycles) on the reference machine, magics use one `imul`. Bulk perft reaches ~140 Mnps. |
| Stack `MoveList` vs `Vec` | Stack array kept: zero heap allocations in movegen. |
| Strict legal movegen vs pseudo-legal + check | Legal generation kept: lets perft bulk-count at the last ply. |
| Aspiration windows (fail-hard search, ±25 from depth 4 and ±50 from depth 6) | Fail-hard versions ~+4, undecided at 4000 games (branches `p2/aspiration`, `p2/aspiration-v2`). On fail-soft with a widening window and shallower fail-high re-search: +44 (2026-10-23, merged). |
| Late move pruning (move-count based) | Without "improving" −21 / −4 (not merged); with improving-scaled move counts +26 (2026-10-21, merged). |
| Futility pruning (static eval margin, fail-hard) | Undecided twice under a 4000-game cap (+10, +13); passed the 2026-10-19 retest (+10.2 ± 6.5, 6652 games) and merged. |
| Internal iterative reductions | Inconclusive at 15,000 games (+2.8 ± 4.4) with the handcrafted eval; a depth ≥ 6 variant is on branch `q10c-iir`. Retest with NNUE gen-1 (depth ≥ 4 without a TT move, not in singular searches): +12.2 ± 8.5, H1 (2026-12-15, merged). |
| TT buckets (4-entry depth/age replacement; 2-entry depth-preferred + always-replace) | Not merged: H0 both (−2.9, +1.9) at 8+0.08 with 16 MB Hash, where the single-slot table rarely fills. Code on `r12-tt`, `r12b-tt`. Retry with longer TC or smaller Hash, or once singular extensions need deep entries to survive. |
| Double / negative singular extensions | Not merged: bundle −13.4 (H0), double only −14.74 (H0), both on top of singular extensions + multicut with NNUE gen-0. Code on `r33-ext`, `r33b-ext`. Retry with a larger margin or after the history package changes move ordering. |
| History pruning (quiet moves with butterfly + 2·continuation below −2000·depth / −1000·depth at depth ≤ 4) | Not merged: −3.1 and −15.5, H0 both. Code on `r35-hp`, `r35b-hp`. The looser threshold hurt more; retry only as part of LMR-by-history (3.7), where bad history reduces instead of pruning. |
| LMR package (3.7: cut nodes, former-PV nodes, history, deeper/shallower re-search, bundled) | Not merged: −1.5, H0 (2026-11-05). Code on `r37-lmr`. Retry the parts singly, ideally after SPSA (Phase 4). History-based reduction alone (/8192): −14.6, H0 (2026-12-15, `r41-lmr-hist`). Cut-node reduction alone: +11.5, H1 (2026-12-15, `r42-lmr-cut`, merged). |
| Capture history (gravity table, bonus/malus on capture cutoffs, added to MVV-LVA) | Not merged: −5.7 (/32) and −5.1 (/8), H0 both times on top of SEE ordering. Code on `q5-caphist`, `q5b-caphist`. Package retry (3.6: SEE threshold shifted by caphist/128, victim + caphist inside good/bad groups, malus on every cutoff): −2.1, H0 (2026-10-30, `r36-caphist`). Retry only for capture pruning in qsearch or after the LMR package. |

## SPRT log

Run with `scripts/run_sprt.sh`, one test at a time, fastchess concurrency 10 (2 of 12 threads free), 8+0.08, UHO_Lichess_4852_v1. Log every result here, including failures.

**Bounds:** from 2026-10-17, early Phase 2 features with large expected gains (PST, TT, move ordering, basic pruning) use `big-gainer` [0, 10]. Switch back to `gainer` [0, 5] once single changes are expected to gain less than ~20 Elo, and note the switch here.

**Switch (2026-10-18):** back to [0, 5] from aspiration windows on (aspiration windows, check extensions, late move pruning, futility pruning are each expected to gain less than ~20 Elo).

| Change | Bounds | Result | Elo | Games |
|---|---|---|---|---|
| Tapered eval + PST (vs Phase 1 search with quiescence) | [0, 5] | H1 accepted | +501 ± 89 | 312 |
| PVS (vs tapered eval) | [0, 5] | H1 accepted | +80 ± 20 | 780 |
| Transposition table (vs PVS) | [0, 10] | H1 accepted | +73 ± 27 | 452 |
| Move ordering: TT move + MVV-LVA (vs TT) | [0, 10] | H1 accepted | +102 ± 33 | 362 |
| Killer moves + history heuristic (vs TT/MVV-LVA ordering) | [0, 10] | H1 accepted | +33 ± 17 | 1028 (rerun; first run cut off at 1658 games by sleep) |
| Null move pruning (vs killers/history) | [0, 10] | H1 accepted | +111 ± 36 | 336 |
| Late move reductions (vs null move pruning) | [0, 10] | H1 accepted | +96 ± 32 | 356 |
| Reverse futility pruning (vs LMR) | [0, 10] | H1 accepted | +130 ± 38 | 282 |
| Aspiration windows ±25 from depth 4 (vs RFP) | [0, 5] | failed: no decision at 4000-game cap | +4.5 ± 8.8 | 4000 |
| Aspiration windows ±50 from depth 6, the one variation (vs RFP) | [0, 5] | failed: no decision at 4000-game cap | +4.1 ± 8.5 | 4000 |
| Check extensions (vs RFP; aspiration not merged) | [0, 5] | H1 accepted | +38 ± 14 | 1666 |
| Late move pruning, depth ≤ 4, after 3 + depth² quiets (vs check extensions) | [0, 5] | H0 accepted | −21 ± 11 | 2576 |
| Late move pruning, depth ≤ 3, after 5 + 2·depth², the one variation (vs check extensions) | [0, 5] | failed: −4 ± 10, LLR −0.99 when the run died at 3284 games (machine offline); H1 out of reach before the 4000 cap, not rerun | −3.9 ± 9.8 | 3284 |
| Futility pruning, depth ≤ 3, margin 150·depth (vs check extensions) | [0, 5] | failed: no decision at 4000-game cap (LLR 1.69) | +9.6 ± 8.2 | 4000 |
| Futility pruning, depth ≤ 4, margin 80 + 80·depth, the one variation (vs check extensions) | [0, 5] | failed: no decision at 4000-game cap (LLR 2.25) | +12.8 ± 8.6 | 4000 |

**Protocol from 2026-10-21 (after the IIR test; integration plan in docs/ROADMAP.md):** bounds are in **normalized Elo (nElo)**, fastchess `model=normalized`, pentanomial game pairs, cap 25,000 games (`ROUNDS=12500`). Gainers: [0, 10] nElo (≈ [0, 5.8] logistic Elo). Enablers, simplifications and speed-ups: [−8, 0] nElo. Time management: 20+0.2. Stop rule unchanged: three features in a row that fail or are inconclusive stop the queue.

**Queue 2026-10-19:** inconclusive results (no decision at the game cap) are logged as "inconclusive" with the Elo estimate. Caps: 15,000 games for [0, 5], 20,000 for futility and the aspiration retest. **Change 2026-10-21:** the time-management test runs at 20+0.2 instead of 40+0.4. A short-lived 10,000-game cap was replaced the same day: [0, 5] tests use pentanomial statistics (game pairs, `-report penta=true`, which fastchess also defaults to) and cap at **25,000 games**; inconclusive at the cap is logged as before. The IIR test already running then keeps its 15,000-game cap because fastchess cannot change it mid-run.

| Change | Bounds | Result | Elo | Games |
|---|---|---|---|---|
| Futility pruning retest, depth ≤ 4, margin 80 + 80·depth (vs main with bench depth 11) | [0, 5] | H1 accepted | +10.2 ± 6.5 | 6652 |
| SEE: good/bad capture ordering, SEE pruning in qsearch and main search (vs futility) | [0, 10] | H1 accepted | +122 ± 35 | 290 |
| Capture history, ordering weight /32 (vs SEE) | [0, 5] | H0 accepted | −5.7 ± 6.2 | 7346 |
| Capture history, ordering weight /8, the one variation (vs SEE) | [0, 5] | H0 accepted | −5.1 ± 6.2 | 8192 |
| Counter move heuristic (vs SEE; capture history not merged) | [0, 5] | H1 accepted | +8.6 ± 5.8 | 8720 |
| Continuation history 1+2 ply, ordering weight 1 (vs counter move) | [0, 5] | inconclusive at 15,000-game cap (LLR 0.06) | +2.1 ± 4.5 | 15000 |
| Continuation history 1+2 ply, ordering weight ×2, the one variation (vs counter move) | [0, 5] | H1 accepted | +8.2 ± 5.6 | 9278 |
| "Improving" heuristic for RFP, LMR and futility margins (vs continuation history) | [0, 5] | H1 accepted | +22.4 ± 10.3 | 2796 |
| Late move pruning retest, (3 + depth²)/(2 − improving), depth ≤ 6 (vs improving) | [0, 5] | H1 accepted | +26.1 ± 11.3 | 2424 |
| Internal iterative reductions, depth ≥ 4 without TT move (vs LMP) | [0, 5] nElo, cap 15,000 (started before the 25k rule) | inconclusive (LLR 0.62) | +2.8 ± 4.4 | 15000 |
| NNUE infrastructure (Evaluator wrapper, `nnue` feature off; non-regression, vs LMP) | [−8, 0] nElo | H1 accepted | −0.45 ± 4.55 (nElo −0.6 ± 6.0) | 13106 |
| Draw hygiene: twofold repetition inside the search, no TT cutoffs at halfmove clock ≥ 90 (vs NNUE infrastructure) | [0, 10] nElo | H1 accepted | +25.2 ± 14.6 (nElo +32.7 ± 18.8) | 1310 |
| TT buckets: 4 entries per 64-byte line, replace shallowest with age counting 8 plies (vs draw hygiene) | [0, 10] nElo | H0 accepted | −2.9 ± 8.4 (nElo −3.6 ± 10.5) | 4184 |
| TT buckets: 2 entries, depth-preferred + always-replace, the one variation (vs draw hygiene) | [0, 10] nElo | H0 accepted | +1.9 ± 4.7 (nElo +2.4 ± 5.8) | 13692 |
| Pawn-structure correction history for the static eval (vs draw hygiene; TT buckets not merged) | [0, 10] nElo | H1 accepted | +20.6 ± 13.0 (nElo +26.7 ± 16.7) | 1654 |
| Fail-soft search: cutoffs, fail-lows, NMP and qsearch return the best score (enabler, vs pawn correction history) | [−8, 0] nElo | H1 accepted | +26.2 ± 15.5 (nElo +33.0 ± 19.5) | 1222 |
| Aspiration windows on fail-soft: ±20 from depth 4, widening by half, fail-high re-searched up to two plies shallower (vs fail-soft) | [0, 10] nElo | H1 accepted | +44.4 ± 20.9 (nElo +54.2 ± 25.2) | 732 |
| Time management: start iterations until the soft limit (was half of it), keep the best move of an aborted iteration, at 20+0.2 (vs aspiration) | [0, 10] nElo | H1 accepted, 0 time losses | +60.6 ± 23.3 (nElo +80.6 ± 30.3) | 504 |
| NNUE gen-0 (768→256)x2→1 SCReLU, trained on 87.3 M HCE self-play positions (950k games, 5000 nodes), 40 epochs, val loss 0.00652; `--features nnue` build with the net embedded (vs HCE main, time management) | [0, 10] nElo | H1 accepted, 0 time losses | +711 (nElo +1604 ± 55); 149.5/152, self-play exaggerates | 152 |
| Singular extensions: TT move searched one ply deeper when the rest fail below tt_score − 2·depth at half depth (depth ≥ 8, vs NNUE gen-0 main) | [0, 10] nElo | H1 accepted | +25.6 ± 14.3 (nElo +35.8 ± 19.9) | 1168 |
| Multicut: return singular_beta when the singular search without the TT move still reaches it and singular_beta ≥ beta (vs singular extensions) | [0, 10] nElo | H1 accepted | +7.3 ± 5.9 (nElo +10.6 ± 8.5) | 6398 |
| Double (≤ 6 per path, margin 20, non-PV) and negative (TT score ≥ beta) singular extensions, bundled (vs multicut) | [0, 10] nElo | H0 accepted | −13.4 ± 12.4 (nElo −19.1 ± 17.6) | 1500 |
| Double singular extensions only (≤ 6 per path, margin 20, non-PV), the one variation (vs multicut) | [0, 10] nElo | H0 accepted | −14.74 ± 12.85 (nElo −21.16 ± 18.41) | 1368 |
| Butterfly history with gravity (±16384) and malus for tried quiets, bonus min(16·depth², 1200) (vs multicut) | [0, 10] nElo | H1 accepted | +37.2 ± 17.1 (nElo +55.2 ± 25.2) | 732 |
| History tables kept across `go` within a game (butterfly and continuation halved, killers cleared; vs gravity + malus) | [0, 10] nElo | H1 accepted | +38.4 ± 17.8 (nElo +54.7 ± 25.1) | 736 |
| History pruning, depth ≤ 4, butterfly + 2·continuation < −2000·depth (vs history kept across go) | [0, 10] nElo | H0 accepted | −3.1 ± 7.5 (nElo −4.6 ± 11.2) | 3708 |
| History pruning at −1000·depth, the one variation (vs history kept across go) | [0, 10] nElo | H0 accepted | −15.5 ± 12.7 (nElo −23.7 ± 19.4) | 1236 |
| Capture history package: SEE threshold + caphist/128, ordering 16·victim + caphist, malus for every capture tried before a cutoff (vs history kept across go) | [0, 10] nElo | H0 accepted | −2.14 ± 6.97 (nElo −3.15 ± 10.28) | 4390 |
| LMR package: cut-node flag (+1), PV or exact-TT node (−1), history/8192, deeper/shallower re-search (vs history kept across go) | [0, 10] nElo | H0 accepted; 7 time losses new, 11 base (first SPRT with any; a training job shared the machine) | −1.53 ± 6.61 (nElo −2.23 ± 9.63) | 4998 |
| Time management at 20+0.2: soft limit × best-move stability (250/120/90/80/75 % from depth 6), single legal move answers at once, one move ≤ half the clock (vs main `a68ff26`; cloud server, 16 dedicated vCPUs, concurrency 15) | [0, 10] nElo | H1 accepted, 0 time losses | +11.28 ± 8.08 (nElo +18.27 ± 13.08) | 2712 |
| NNUE gen-1 net (same architecture and training settings, 104.6 M positions from gen-0 self-play) vs gen-0, both on main `a68ff26`, 8+0.08 (cloud server, 16 dedicated vCPUs, concurrency 15) | [0, 10] nElo | H1 accepted, 0 time losses | +293.9 ± 46.9 (nElo +500.6 ± 50.8); 152/180, no lost game pair, self-play exaggerates | 180 |
| Time management: movestogo 40 instead of 25 when the GUI sends none, at 20+0.2 (branch `r39-mtg`, vs main v1.1 `e66a227`; reference machine, concurrency 10) | [0, 10] nElo | H0 accepted, 0 time losses | −16.60 ± 12.13 (nElo −28.57 ± 20.84) | 1068 |
| Internal iterative reduction: one ply less at depth ≥ 4 without a TT move, not in singular searches (branch `r40-iir`, vs main `1ea09fc`; reference machine, concurrency 10) | [0, 10] nElo | H1 accepted | +12.19 ± 8.52 (nElo +19.58 ± 13.67) | 2480 |
| LMR by history alone: reduction − (butterfly + continuation history)/8192 (branch `r41-lmr-hist`, vs main with IIR `2954b0e`; a first run stopped by the agent's time limit at 642 games, −10.8 ± 17.6, was restarted from zero) | [0, 10] nElo | H0 accepted, 0 time losses | −14.55 ± 11.68 (nElo −24.12 ± 19.32) | 1242 |
| LMR one ply more at cut nodes (cut-node flag threaded through the search as in `r37-lmr`, nothing else from that package; branch `r42-lmr-cut`, vs main with IIR `2954b0e`; stopped by the agent's 2 h limit at 2620 games, LLR 2.54, and resumed from fastchess's saved state) | [0, 10] nElo | H1 accepted, 0 time losses | +11.45 ± 8.21 (nElo +18.28 ± 13.10) | 2702 |
| ProbCut: null-window nodes at depth ≥ 5, captures/promotions with SEE ≥ probcut_beta − static eval, probcut_beta = beta + 200, qsearch then depth − 4, TT lower bound at depth − 3; skipped when a TT entry of depth ≥ depth − 3 is below probcut_beta (branch `r43-probcut`, vs main `29e98ae`; bench rose 240761 → 293179) | [0, 10] nElo | H0 accepted, 0 time losses | −10.18 ± 10.30 (nElo −16.48 ± 16.65) | 1672 |

**Stop rule hit 2026-11-05:** the stop rule applies after three failures in a row, and 3.5, 3.6 and 3.7 (LMR package, H0) failed in a row. The feature queue pauses until after the v1.0 release; then the next steps are decided.

## Future roadmap

The step-by-step plan is docs/ROADMAP.md. Done so far: its Phases 1–2 and Phase 3 up to 3.7.

### NNUE

Merged 2026-10-22 (SPRT [-8, 0] nElo H1, no-op in the default build): inference, search integration behind the `nnue` feature, `aqueval datagen`, own trainer, netviz loader. Plan, architecture, file format and training steps: docs/NNUE.md.

**Gen-1 net (default since 2026-11-07): `nets/aqueval-gen1-7ae6f8c0.nnue`** (sha256 `7ae6f8c049a2639a0d4d58e48a675d5682eff8bf65205ab6e2d0c560b116c322`).

- **Training data provenance:** as for gen-0: only aqueval chess's own self-play, now scored by the NNUE gen-0 engine. No external data, evaluations, nets or tablebases.
- **Data:** `aqueval datagen --out ~/tools/nnue-data/gen1 --threads 10 --games 1030000 --nodes 5000 --seed 2` with the v1.0.0 NNUE gen-0 build (bench 953967). 1,030,000 games, 104,609,306 kept positions (~102 per game). 2026-11-06 15:17 → 2026-11-07 16:55.
- **Architecture and training:** unchanged from gen-0 ((768 → 256)x2 → 1 SCReLU; `train.py train --epochs 40 --in-memory` with the same defaults and seed 1), but on one RTX 4090 (cloud, PyTorch 2.8.0+cu128, `--threads 16`): ~2.9 M positions/s, 36 s per epoch. Final validation loss 0.005985 (epoch 1: 0.006646; not comparable with gen-0's, other data).
- **Results:** SPRT vs gen-0 [0, 10] nElo H1, +294 ± 47 after 180 games (152/180, self-play exaggerates). No gauntlet against Stockfish yet.

**Gen-0 net (default 2026-10-26 → 2026-11-07): `nets/aqueval-gen0-74884169.nnue`** (kept in `nets/`).

- **Training data provenance:** trained only on positions from aqueval chess's own self-play, scored by aqueval chess's own handcrafted-eval search and labelled with the results of those self-play games. No Stockfish, Leela or other external data, evaluations, nets or tablebases were used anywhere in data generation or training.
- **Data:** `quant datagen --out ~/tools/nnue-data/hce1 --threads 10 --games 950000 --nodes 5000 --seed 1` (binary then named quant), run with the HCE build of `809fbd0` (main after Phase 1). 950,000 games, 87,300,646 kept positions (~92 per game), filters and adjudication as in docs/NNUE.md. 2026-10-23 07:48 → 2026-10-24 02:08.
- **Architecture:** (768 → 256)x2 → 1, SCReLU, quantised as in docs/NNUE.md (QA/QB, bullet quantised.bin layout).
- **Training:** `scripts/nnue/train.py prepare` then `train --epochs 40 --threads 10 --in-memory` with the defaults of `ad8c05e`: batch 16384, AdamW lr 1e-3 with cosine decay to 1e-5, weight decay 0, wdl 0.25, sigmoid scale as in the script, seed 1, 200,000 positions held out for validation. Final validation loss 0.006517 (epoch 1: 0.007002). CPU only (PyTorch 2.14.1+cpu). Paused after epoch 22 and resumed from `epoch022.pt` after a reboot, so a bit-identical rerun needs the same resume point (the shuffle RNG restarts on resume).
- **Results:** SPRT vs HCE main [0, 10] nElo H1 (149.5/152, self-play exaggerates); gauntlet ~2875 vs SF 17 limited (table above).

- Decided 2026-10-22: PyTorch (CPU build, in a venv) for training.
- Next: wider first layer, king buckets, output buckets, gen-2 data with the gen-1 engine (docs/ROADMAP.md Phase 5). Training on a rented GPU takes ~25 min instead of ~15 h on the reference CPU.

### Scaling

- SPSA tuning of search parameters
- Lazy SMP multithreading
- Syzygy tablebase probing
- Time management refinement: node-based scaling, eval instability (best-move stability merged 2026-11-07)
- Submit to CCRL once stable

## Process rules

1. Changes not meant to alter behaviour must keep the bench signature; every signature change goes in CHANGELOG.md with a reason.
2. `cargo test --release` (includes perft) must pass after every change.
3. No heap allocations in movegen, make/unmake and search.
4. Open tasks are in TASKS.md.
5. SPRT: gainers [0, 10] nElo, enablers/simplifications/speed-ups [−8, 0] nElo, cap 25,000 games (protocol from 2026-10-21 above); log all results above.
6. One commit per completed milestone.
7. Ask the user before any large architectural change.

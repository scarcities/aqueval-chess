# CHANGELOG — aqueval chess

Until 2026-11-06 the engine was called Quant. Entries before the rename keep the old name, paths and variables.

Every merged change, with bench signature and nps where relevant. Measured on the reference machine (6 cores / 12 threads, AVX2), release build.

## Unreleased

### Small ProbCut before the static eval (bench 241604 → 227745)
- The cut by a hash score 300 above beta now comes right after the ordinary hash cut. It used to come after the net's eval, reverse futility pruning, razoring and the null move search, which cost time and often answered the same question with less evidence.
- SPRT 8+0.08 [0, 10], 16 MB, vs main 79e2139: +4.2 ± 3.2 Elo (nElo +7.5 ± 5.7), H1 after 14,130 games (2027-01-01), one loss on time.
- Confirmed at 20+0.2, 64 MB, together with the next entry, against main 472c1c6: +14.1 ± 8.1 Elo in 2,000 games (2027-01-01), one loss on time by the old version.

### Small ProbCut (bench 191337 → 241604)
- A null-window node now ends at once with beta + 300 when the hash table holds a score at least that high from a search at most four plies shallower. As with the ordinary hash cut, not within ten moves of the 50-move limit and never on mate scores.
- One of twenty-four search ideas measured together at 80,000 nodes per move; picked early because it stood out.
- SPRT 8+0.08 [0, 10], 16 MB, vs main 472c1c6: +8.8 ± 6.6 Elo (nElo +15.9 ± 11.9), H1 after 3,304 games (2026-12-31), no losses on time in either engine. Confirmed at 20+0.2 together, see above.

### No reverse futility pruning in singular searches (bench 230768 → 191337)
- A singular search asks whether the other moves come close to the best one. Reverse futility pruning could answer with the static eval of the whole position, which includes the move that is left out. Such searches now go on to the moves.
- SPRT 8+0.08 [0, 10], 16 MB, vs main cde7e9d: +7.7 ± 5.9 Elo (nElo +14.5 ± 11.0), H1 after 3,818 games (2026-12-31), no losses on time in either engine. The same change on an older main had stayed undecided at +2.8 ± 3.0 Elo after 17,080 games, so the true gain is probably nearer to 4.
- Confirmed at 20+0.2, 64 MB, together with the four entries below, against main 0017658: +44.7 ± 10.7 Elo in 1,220 games (2026-12-31), no losses on time. 2,000 games were planned; the match was ended early to free the machine.

### More time for a falling score (bench 230768, same search)
- From depth 6 on the soft limit now also depends on the score: compared with the score after the previous move and with that of three iterations ago, a drop gives up to 170 % of the time and a rise down to 70 % (`falling_pct`). Both sides of the test used the same share of their clock.
- SPRT 8+0.08 [0, 10], 16 MB, vs 426a094: +5.8 ± 4.7 Elo (nElo +11.0 ± 8.8), H1 after 5,996 games, no losses on time in either engine. The test was paused once after 2,898 games and went on with the same binaries. Confirmed at 20+0.2 together, see above.

### Tables loaded ahead of time (bench 230768, same search)
- The search used to ask for the child's hash table line only after making the move, just before it was needed. Now it asks for that line and for the eval cache slot before the move is made and before the last pruning check, from a hash that leaves out castling and en passant (`Board::key_after`).
- The correction entries of a position and the hash line of the null move are asked for while the net computes the eval.
- Time per node, same search tree, in searches of 120,000 nodes from game positions: 0.97 of main 171cef3 on the quiet reference machine, 0.91 with every core busy, when memory answers slower. Loading the net's weight rows ahead of time as well changed nothing.
- SPRT 8+0.08 vs main 171cef3, non-regression bounds [-8, 0]: H1 after 1,800 games, +11.4 ± 8.6 Elo, no losses on time in either engine. Confirmed at 20+0.2 together, see above.

### gen-6 net, four king zones (bench 259052 → 230768)
- New default net `nets/aqueval-gen6-9b8bae7f.nnue`, (4x768 → 768)x2 → 1. The own king's square now picks one of four sets of feature weights: a1/b1, c1/d1, second rank, further up, all seen after mirroring (`Network::view`). A knight on f5 can be worth something else depending on where the king stands.
- Trained from the gen-5 net: a shared part that starts as gen-5 plus a part per zone that starts at zero, 8 epochs on 1,253 M positions, all from aqueval chess's own play. An earlier try with zones on 222 M positions had overfitted.
- A king that changes its zone rebuilds its own view from the last one of the same kind. The first version did so again for every line below the king's move, 0.14 times per node; now it is done once and undone down to the king's move, so all lines start from there. Time per node 0.93 of the first version and 1.06 of the previous build, in searches as short as in a game at 8+0.08. The engine still plays nets without zones when built with one.
- At 25,000 nodes per move against the gen-5 net: +34.9 ± 6.8 Elo, 5,000 games.
- The first, slower version was stopped undecided against main 99aa9fd at 8+0.08 [0, 10]: +4.5 ± 4.6 Elo, 7,040 games.
- SPRT of this version, 8+0.08 [0, 10], 16 MB, vs main 99aa9fd: +26.1 ± 13.1 Elo (nElo +44.9 ± 22.4), H1 after 922 games (2026-12-30), no time losses. A test this short tends to overstate the gain; together with the first version's games about +15 is more likely. Confirmed at 20+0.2 together, see above.
- On a Mac at 20+0.2, 64 MB, this net and the tables loaded ahead of time against main 99aa9fd: +38.2 ± 8.4 Elo in 2,000 games (2026-12-31), no losses on time.

### Large memory pages on Linux (bench 259052, same search)
- Hash, net, correction and continuation history and the eval cache ask Linux for 2 MB pages (`src/pages.rs`). The search jumps around in these tables all the time, and with 4 KB pages many of the reads miss the CPU's address cache as well. If the system refuses, nothing changes. Windows and macOS are untouched.
- Time per node, same search tree: 0.963 of main 0017658 on the reference machine, where the system hands out large pages without being asked; 0.92 at 16 MB and 0.87 at 256 MB hash on a cloud machine that only gives them on request, as many distributions do.
- SPRT 8+0.08 [-8, 0], 16 MB, vs main 0017658: +5.3 ± 6.5 Elo (nElo +9.6 ± 11.9), H1 after 3,292 games (2026-12-29). 52 games were lost on time (27 by the new version, 25 by main), nearly all in two spells of a few minutes in which another job had filled the machine's memory; without those pairs LLR 2.99, still H1. Confirmed at 20+0.2 together, see above.

### gen-5 net, mirrored inputs, twice the data (bench 228900 → 259052)
- New default net `nets/aqueval-gen5-adadccc9.nnue`, (768 → 768)x2 → 1 as before, trained for 20 epochs on 912.8 M instead of 455.7 M positions, all from aqueval chess's own play. 97 M of them come from inside search trees instead of from the games. Validation loss on the same games 0.007784 → 0.007745.
- Mirrored inputs: a view whose own king stands on files e-h is flipped left to right, so every position also teaches its mirror image. The last byte of the net file marks such a net; the engine still plays plain ones. A king crossing between files d and e rebuilds its own view. Bench nps 0.935 of the previous build on the reference machine (40 pairs, under load, not the same tree).
- At 25,000 nodes per move, 10,000 games each against main 764a930: +93.5 ± 5.2 Elo, gen-4b +68.4 ± 5.1.
- SPRT 8+0.08 [0, 10], 16 MB, with the search of main 1832e47 on both sides: +13.6 ± 9.1 Elo (nElo +22.4 ± 15.0), H1 after 2,066 games (2026-12-28). No time losses. Confirmed at 20+0.2 together with the other two of lab round 4, lab round 5 and the gen-5 net: +56.8 ± 8.7 Elo against main 72e9932 in 2,000 games (2026-12-28).

### Search: eight winners of the fifth lab round (bench 205921 → 228900)
- A TT entry remembers whether its position was ever in a principal variation (one bit, taken from the age). Such nodes are not cut by reverse futility pruning, and their quiet moves are reduced one ply less, as in PV nodes before.
- Late move reductions: one ply more for quiet moves that lose material by SEE, one ply less where the correction history moves the eval by more than 50.
- Quiet move order: a knight, bishop, rook or queen gets 8,000 in history units for leaving the attack of a pawn and loses as much for walking into one.
- The best quiet move of a PV node teaches the histories like a move that cut.
- History bonuses are steeper: 260·depth − 120, capped at 1800 (before 180·depth − 80, capped at 1250).
- The search that tests a TT move for being singular runs at a third of the depth instead of half.
- 28 ideas were measured at once in 1,200 matches between random combinations and their opposites (48,000 games, 80,000 nodes per move); each of the eight above one standard error went into the joint SPRT.
- SPRT 8+0.08 [0, 10], 16 MB, vs main 1832e47: +6.1 ± 4.9 Elo (nElo +10.8 ± 8.6), H1 after 6,226 games (2026-12-28). 13 time losses, 8 of them by the old version, in clusters on both sides while the PC was under load. The tested build had the ideas as switches; this code searches the same nodes in 400 positions to depth 14. Confirmed at 20+0.2 together with the other two of lab round 4, lab round 5 and the gen-5 net: +56.8 ± 8.7 Elo against main 72e9932 in 2,000 games (2026-12-28).

### Search: eight winners of the fourth lab round (bench 180480 → 205921)
- Razoring: up to depth 3, a node whose eval is more than 450 + 250 per ply below alpha goes to quiescence, and is done if that agrees.
- History bonuses grow with the depth (180·depth − 80) instead of its square, still capped at 1250.
- Killers and the counter move no longer have a fixed place before all other quiet moves. They get a head start of 16,000, 10,000 and 8,000 in history units, so a move with a much better history passes them.
- Quiescence skips captures that win no material when the eval plus 250 does not reach alpha.
- Singular extensions: two plies less instead of one for a TT move that is not singular and has a score above beta (not in PV nodes).
- SEE pruning margins half as wide again: −146 per ply for captures, −75 for quiet moves.
- With an increment and no `movestogo`, time is shared over 20 instead of 25 moves.
- Draws score one centipawn above or below zero, so the search does not settle on the first one.
- 35 ideas were measured at once in 300 matches between random combinations and their opposites (12,000 games, 8+0.08); each of the eight above one standard error went into the joint SPRT.
- SPRT 8+0.08 [0, 10], 16 MB, vs main 72e9932: +33.4 ± 14.4 Elo (nElo +61.5 ± 26.4), H1 after 668 games (2026-12-27). No time losses. A test stopped this early overestimates the gain. The tested build had the ideas as switches; this code searches the same nodes in 400 positions to depth 14. Confirmed at 20+0.2 together with the other two of lab round 4, lab round 5 and the gen-5 net: +56.8 ± 8.7 Elo against main 72e9932 in 2,000 games (2026-12-28).

### gen-4b net, 768 wide, more data (bench 216919 → 180480)
- New default net `nets/aqueval-gen4b-6b235ba0.nnue`, (768 → 768)x2 → 1: same targets and settings as gen-4a, 768 instead of 512 hidden neurons per side, trained on 455.7 M instead of 313.4 M positions from aqueval chess's own self-play. Validation loss on the same games 0.007954 → 0.007784. Bench nps 0.898 [0.872, 0.914] of the previous build on the reference machine (60 pairs, under load).
- The output weights are rounded together so that the errors cancel out on sample positions, instead of one by one: +13.0 ± 7.2 Elo for an earlier 768-wide net at 25,000 nodes per move (two matches of 10,000 games against the same opponent). The trainer extension and this step are not in the repository yet.
- SPRT 8+0.08 [0, 10], 16 MB, vs main 79e0d61: +29.2 ± 14.5 Elo (nElo +48.0 ± 23.6), H1 after 834 games (2026-12-27). No time losses. A test stopped this early overestimates the gain. Not yet confirmed at 20+0.2.

### Search: nine winners of the third lab round, correction history learns from the node's own eval (bench 286012 → 216919)
- Singular extensions: two plies when every other move is more than 40 cp below the singular bound (not in PV nodes); one ply less for a TT move that is not singular where the node should fail high anyway.
- Transposition table: an entry of the same position and search keeps its place only if it is more than three plies deeper than the new one.
- No null move when the TT says the score is below beta.
- Late move pruning reaches depth 10 and starts after 3 + depth² / 4 quiet moves instead of (3 + depth²) / 2 when the eval is not improving.
- Late move reductions: one ply more when more than three replies to this node's moves have failed high.
- History: a quiet move that cuts from the TT earns it too, and a cutoff more than 60 cp above beta counts as one ply deeper.
- Quiescence in check: once an evasion avoids mate, quiet evasions are skipped.
- The correction history learns from the eval the node started with. Before, that eval was worked out again from corrections that had moved on in the subtree since.
- 41 ideas were measured at once in 300 matches between random combinations and their opposites (12,000 games, 8+0.08); each of the nine above one standard error went into the joint SPRT.
- SPRT 8+0.08 [0, 10], 16 MB, together with the net eval cache below, vs main c46f966: +32.1 ± 14.4 Elo (nElo +58.2 ± 25.9), H1 after 694 games (2026-12-26). No time losses. A test stopped this early overestimates the gain. The tested build had the ideas as switches; this code searches the same nodes in 400 positions and takes 2.7 % less time. Not yet confirmed at 20+0.2.

### Speed: net evals are kept in a small cache (bench unchanged)
- A node that is cut by its static eval alone (stand pat, reverse futility) leaves no transposition table entry, so the net ran again at the next visit: 25.5 % of all evals in 60 game positions with 400,000 nodes each were repeats. Every search thread now keeps 131,072 evals (1 MB), which catches most of them.
- The search is the same node for node: every info line of 400 game positions to depth 14 agrees. Time against the previous entry on game positions with 400,000 nodes each, no profile: 0.957 [0.944, 0.982] on the reference machine (50 pairs, under load), 0.950 [0.935, 0.972] in cycles on an Apple M2 (15 pairs). With wider nets 0.925 [0.859, 0.966] (768) and 0.959 [0.923, 0.977] (1024) on the reference machine, 0.913 and 0.926 on the M2. Tested together with the entry above.

### Handcrafted evaluation removed, clean-up (bench unchanged, 286012)
- The handcrafted eval, the build without a net (`--no-default-features`) and the option `UseNNUE` are gone. Every search change used to need two bench numbers and two test runs; the net has been the default since 2026-10-26.
- Unused functions and the nets before gen-4a are deleted from the tree; the git history keeps them.
- `EvalFile` rejects a file whose padding is not zero. Before, any file of the right size was played with.
- `eval` also prints the value the search uses, which is damped with few pieces on the board.
- When the input ends without `quit` (commands piped in by a script), a search with a limit still prints its `bestmove`.
- Published binaries: the build stops if the binary's bench number differs from the tested one, and the Windows exe no longer needs `VCRUNTIME140.dll`. CI also tests on ARM and the tuning build.

### Speed: skipped quiet moves are not scored, lookups once per node (bench unchanged)
- When late move or futility pruning already applies before the quiet moves are generated, those that do not give check are left out before they are scored, not after.
- `Board::check_info` works out once per node from which squares each piece type checks and which pieces uncover a check; `gives_check` then only looks the move up.
- The places in the correction history are worked out once per node instead of again for every update, and the entry by the last two moves is prefetched as soon as the move is known.
- Butterfly and continuation history are 16 instead of 32 bits wide (2.5 → 1.2 MB per thread).
- Fewer branches the CPU cannot predict: selecting the next move, piece values, attacked squares.
- The search is the same node for node: every info line of 400 positions to depth 15 agrees. Bench time at depth 15 against the previous entry, both with a profile: 0.927 [0.918, 0.931] on the reference machine (30 pairs, under load), 0.900 [0.895, 0.911] on a Xeon at 2.2 GHz (25 pairs). Both entries together against 25482cb: 0.760 [0.756, 0.764] on the Xeon (30 pairs), 0.792 [0.786, 0.797] on an Apple M2 without a profile.
- Both entries together vs main 8301fc1: bench time at depth 15 without a profile 0.78 on the reference machine (8 pairs, under load). SPRT 8+0.08 [0, 10], 16 MB: +50.3 ± 17.5 Elo (nElo +90.8 ± 31.1), H1 after 480 games (2026-12-26). A test stopped this early overstates the gain; expected were +15 to +25. In the games the new version searched 0.60 ± 0.06 plies deeper. Three time losses within four seconds (two by main, one by the new version), when the machine stalled for a moment.

### Speed: no work for quiet moves that are skipped anyway (bench unchanged)
- Whether a quiet move gives check is read off the position (`Board::gives_check`). Late move pruning and futility pruning used to make and take back every move for it.
- Once late move or futility pruning applies at a node, it applies to every later quiet move, so those that do not give check are dropped before the list is sorted.
- Move ordering looks up the two continuation history rows, the killers and the history half once per node instead of once per move, and the attacked squares only when a quiet move needs them.
- The search is the same node for node: every info line of 400 positions to depth 15 agrees. Bench time at depth 15, both sides built with a profile: 0.862 [0.856, 0.875] on the reference machine (15 pairs, under load), 0.836 [0.830, 0.840] on a Xeon at 2.2 GHz (30 pairs). Apple M2, without a profile: 0.868 [0.863, 0.875].

### Transposition table: four entries per cache line (bench 289389 → 286012; handcrafted build 580022 → 549312)
- A bucket holds four entries (64 bytes) instead of two. A new position takes the slot with the least depth, where every search since an entry was written counts as eight plies less. Before, slot 0 kept the deeper entry of the current search only and slot 1 was always replaced.
- It matters when the table is full: at CCRL 40/15 with 4 threads and 256 MB about five nodes per entry are searched on each move, in our usual tests a quarter of a node.
- SPRT 8+0.08 [0, 10] with 1 MB hash (about four nodes per entry) vs main 25482cb: +13.3 ± 8.7 Elo (nElo +23.5 ± 15.4), H1 after 1,964 games (2026-12-26). No time losses. Before that, at a fixed 200,000 nodes per move and 1 MB: +19.8 ± 11.6 over 1,262 games.
- With a nearly empty table (16 MB) no gain: SPRT [−8, 0] stopped undecided after 2,680 games at −2.7 ± 7.8 Elo. Speed unchanged.

### gen-4a net, more data (bench 293631 → 289389; handcrafted build unchanged, 580022)
- New default net `nets/aqueval-gen4a-8cbde0f4.nnue`: same architecture and settings as gen-3aux512, trained on 313.4 M instead of 221.7 M positions. The 91.7 M new ones are the first part of the gen-4 self-play data. Validation loss on the same games 0.008027 → 0.007954.
- SPRT 8+0.08 [0, 10], net against net with the search of main 764a930: +18.4 ± 11.0 Elo (nElo +30.4 ± 18.1), H1 after 1,420 games (2026-12-26). No time losses.
- Again with today's search, together with the four-entry transposition table, vs main 25482cb, 8+0.08, 16 MB, [0, 10]: +17.5 ± 10.3 Elo (nElo +31.4 ± 18.4), H1 after 1,372 games (2026-12-26). No time losses. Not yet confirmed at 20+0.2.

### Search: losing captures, time by nodes, two corrections, history by threats (bench 354743 → 293631; handcrafted build 626911 → 580022)
- Captures that lose material (they come last) are searched one ply less at first, from depth 3 and the fourth move on, unless a check is involved.
- The soft time limit also depends on how many of the nodes the best move took: twice the time at a share of 0 %, half at 100 %.
- The correction history has one more table, indexed by the last two moves.
- Quiescence search returns the middle between the static eval and beta when the eval alone is above beta.
- The butterfly history is split by whether the opponent attacks the square the piece comes from and the one it goes to.
- Null move pruning reduces one ply more for every 200 cp the static eval is above beta, at most three.
- Picked from 15 ideas in one run of 24,000 games that switched all of them on and off at random (rule fixed beforehand: lower 95 % bound above 0), then tested together in new games.
- SPRT 8+0.08 [0, 10] vs main 764a930, one thread, together with the next two entries: +14.6 ± 9.3 Elo (nElo +25.8 ± 16.5), H1 after 1,710 games (2026-12-26). No time losses. Not yet confirmed at 20+0.2.

### Search: static eval kept in the TT (bench unchanged)
- An entry also holds the static eval of its position before the correction history (14 bits; none in check or from 8192 cp on), so a TT hit that does not cut saves the net evaluation. The search is the same node for node. About 1 % faster on the reference machine.

### UCI: `Threads` (bench unchanged with one thread)
- Lazy SMP: with `Threads` above 1 (up to 256) every thread searches the same position with its own history tables; only the transposition table is shared. The main thread keeps the time and node limits and answers.
- The transposition table has no locks. An entry is two atomic words, the first being key ^ data, so an entry torn by two threads writing at once matches no key.
- 4 threads vs 1 on an Apple M2, 10+0.1: +121 ± 27 Elo over 200 games. With one thread the change costs about 1.5 % speed on the reference machine.

### Speed: NEON kernel, builds with a profile (bench unchanged)
- aarch64 CPUs compute the net's output with NEON instead of the scalar loop, and prefetch the transposition table. Self-play data generation on an Apple M2 takes 43 % of the time, with a profile 35 %; the data are the same byte for byte. x86-64 is unchanged.
- `make pgo` (`scripts/pgo.sh`) compiles with a profile of `bench`; the release workflow builds the binaries this way. Bench time on the reference machine 0.978 [0.966, 0.991] of a plain build when idle (120 pairs), 0.965 [0.952, 0.973] with ten games running beside it (150 pairs).

### gen-3aux512 net, twice as wide (bench 306672 → 354743; handcrafted build unchanged, 626911)
- New default net `nets/aqueval-gen3aux512-f28729f0.nnue`, (768→512)x2→1: same data, targets and settings as gen-3aux, 512 hidden neurons per side instead of 256. Validation loss 0.008295 → 0.008027. Bench nps −16 % on the reference machine.
- At a fixed 25,000 nodes per move +55.8 ± 5.4 Elo vs gen-3 over 10,000 games (gen-3aux: +6.7 ± 5.2). Cross-check: the 512-wide build with the gen-3 net padded by zeros searches exactly the tree of the 256-wide build.
- SPRT 8+0.08 [0, 10] vs main d9c7e34: +29.1 ± 14.2 Elo (nElo +47.9 ± 23.2), H1 after 862 games (2026-12-25). No time losses. Not yet confirmed at 20+0.2.

### gen-3aux net (bench 276673 → 306672; handcrafted build unchanged, 626911)
- New default net `nets/aqueval-gen3aux-1d498715.nnue`: same architecture, data and settings as gen-3, but trained with two extra outputs that predict what the same game's search score will be a few moves later. They only shape the shared layer (loss weight 0.25) and are dropped on export, so the net has the same size and speed as before.
- Picked from four net variants with 10,000 games each at 25,000 nodes per move (+6.7 ± 5.2 Elo vs gen-3), then tested with new games.
- SPRT 8+0.08 [0, 10] vs main 32bbac0: +11.2 ± 7.9 Elo (nElo +18.7 ± 13.1), H1 after 2,700 games (2026-12-25). No time losses. Not yet confirmed at 20+0.2.

### Search: correction history for pieces, eval damped in endgames, late move pruning spares checks (bench 326945 → 276673; handcrafted build 665861 → 626911)
- The correction history has two more tables, indexed by White's and by Black's pieces other than pawns. The three entries are added up and all take the same step, the error their sum leaves.
- The net overrates endgame advantages, so its eval is scaled down with fewer than 24 pieces on the board: factor 0.86 at 15 pieces, 0.69 at 4. The handcrafted eval is not scaled.
- Late move pruning no longer skips quiet moves that give check.
- Picked from 14 ideas in one run of 16,000 games that switched all of them on and off at random (rule fixed beforehand: lower 95 % bound above 0), then tested together with new games.
- SPRT 8+0.08 [0, 10] vs main ba3f016: +10.5 ± 7.7 Elo (nElo +16.8 ± 12.3), H1 after 3,070 games (2026-12-25). 13 games were lost on time (6 by the new version, 7 by main), 12 of them within four minutes in which other jobs overloaded the machine; without those pairs LLR 3.02, still H1. Not yet confirmed at 20+0.2.

### Search: SPSA-tuned constants (bench 265744 → 326945; handcrafted build 732036 → 665861)
- The search margins, depths and history constants moved to `src/search/params.rs`. A normal build folds them into constants; only the new `tune` feature (never in a release) offers them as UCI options. The move alone left the bench at 265744.
- SPSA on the gen-3 net, 18 constants, 44,800 games at 8+0.08. Rounded, eight of them changed: RFP_MARGIN 80 → 86, NMP_DIV 4 → 3, SEE_CAPTURE −100 → −97, FUT_MARGIN 80 → 79, FUT_IMPROVING 80 → 83, FUT_OTHER 40 → 47, HIST_MUL 16 → 17, HIST_MAX 1200 → 1250.
- SPRT 8+0.08 [0, 10] vs main d2a3d15: +4.4 ± 3.3 Elo (nElo +7.4 ± 5.6), H1 after 15,030 games (2026-12-24). No time losses. Not yet confirmed at 20+0.2.

### UCI: bad positions are reported, full PV and hashfull in `info` (bench unchanged)
- `position` with an invalid FEN or an illegal move used to be ignored or cut short without a word, and the next `go` searched another position than the GUI meant. Now an `info string ERROR: …` says what was ignored; the behaviour is otherwise the same.
- `info` prints the whole principal variation from the TT (legal moves only, ends at a draw) instead of the best move alone, and `hashfull`.

### UCI: a net that cannot be loaded is an error (bench unchanged)
- After `setoption name EvalFile` with a file that cannot be loaded, the engine used to go on silently with the previous net. Now the next `go`, `bench` or `eval` prints an error and ends the engine with exit code 1; loading a valid net (or `<embedded>`) first clears the error.

### gen-3 net (bench 394306 → 265744; handcrafted build unchanged, 732036)
- New default net `nets/aqueval-gen3-566f62ea.nnue`, same architecture (768→256)x2→1 SCReLU and training settings as gen-2 (40 epochs, wdl 0.25). Trained on 221.7 M positions from gen-2 self-play datagen (252.9 M raw, exact duplicates removed), games started from human Lichess opening positions plus random moves, validated on separate games.
- SPRT 8+0.08 [0, 10] vs main with gen-2: +60.0 ± 21.3 Elo, H1 after 450 games; confirmed at 20+0.2 (concurrency 6): +55.8 ± 19.1 Elo, H1 after 440 games (2026-12-21). No time losses.

### Search: TT prefetch, move lists left uninitialised (bench 394306 unchanged; handcrafted build 732036 unchanged)
- After a move is made, the child's TT bucket is prefetched (x86_64 `_mm_prefetch`, a no-op elsewhere), so the probe at the next node finds it in cache more often.
- `MoveList` and the move picker's key array are no longer zeroed on creation (`MaybeUninit`, about 3 KB per node). `MoveList::count` is private, so only `push`, `clear` and `truncate` change it and every slot below it is written; the slices over the list rely on this. New test for the initialised prefix (push to capacity, reverse, truncate, copy, clear); Miri passes the movegen tests.
- nps on bench (one pinned core, 60 alternating runs, idle machine): +6.5 % median vs main b150da4 (+6.1 % in a first set of 20). Each change alone measured about +3–4 %.
- SPRT 8+0.08 non-regression [−8, 0] vs main: prefetch +5.1 ± 6.6 Elo, H1 after 3484 games; uninitialised lists +9.7 ± 8.6 Elo, H1 after 2192 games. Combined, confirmed at 20+0.2 (concurrency 6) non-regression vs main b150da4: +18.1 ± 10.5 Elo, H1 after 1132 games (2026-12-21). No time losses.

### Search: staged move picker (bench 394799 → 394306; handcrafted build 731854 → 732036)
- `alpha_beta` no longer generates and sorts every move up front: TT move, then captures by MVV-LVA with SEE computed only when a capture is reached (losing ones wait), then quiet moves, generated and scored (killers, counter move, history) only once no capture has cut, then the losing captures. Moves are selected; after three selections the rest of a list is sorted once. New generators `generate_captures` / `generate_quiet_moves` split the legal list by capture (tested on 100k positions). For fixed heuristics the order equals the old full sort (randomized test); the bench changes because quiet moves are scored later, with history updated by the capture subtrees.
- nps on bench (one pinned core, 20 alternating runs): +9 % median vs main cbf6a32.
- SPRT 8+0.08 [0, 10] vs main cbf6a32: +19.2 ± 11.3 Elo, H1 after 1434 games; confirmed at 20+0.2 (concurrency 6): +14.6 ± 9.3 Elo, H1 after 1734 games (2026-12-20). No time losses.

### Search: TT move before move generation, move order ties broken by the move (bench 385926 → 394799; handcrafted build 573148 → 731854)
- A legal TT move (checked with `Board::is_legal`, covered by a randomized test against the legal move list) is searched before the remaining moves are generated, so a TT cutoff skips move generation. Ties in the main search's move order are broken by the move, so the order no longer depends on generation order. Roughly +20 % nps, measured under load, not on an idle machine; at equal time about +0.15 plies deeper on average (+0.07 early, +0.20 late in the game).
- SPRT 8+0.08 [0, 10] vs main 458b099: +10.8 ± 7.9 Elo (nElo +17.5 ± 12.7), H1 after 2858 games, 0 time losses (2026-12-19). Before on the r60 base (r56, without TT buckets): +7.6 ± 6.0 Elo, H1 after 4984 games.

### Quiescence: only noisy moves generated (bench 409217 → 385926; handcrafted build 594263 → 573148)
- Out of check the quiescence search generates only captures and queen/knight promotions instead of the full move list filtered afterwards; stalemate is still detected (a king-move test, then the full list). Move order ties are broken by the move, so the order no longer depends on generation order (this changes the bench). Roughly +15 % nps, measured under load, not on an idle machine.
- SPRT 8+0.08 [0, 10] vs main 27954cc: +42.6 ± 17.3 Elo, H1 after 590 games (2026-12-19). Before on the r56 base (without TT buckets): +53.3 ± 18.5 Elo, H1 after 460 games. Why the gain is this large is not established.

### Bug fixes: UCI, draws in the search, en passant, datagen, trainer (bench 411964 → 409217; handcrafted build 643563 → 594263)
- UCI: negative clocks mean no time left, `movestogo 0` is ignored, `movetime` uses its whole time, sudden death keeps more reserve; `setoption` stops a running search (no deadlock) and clears the TT when the eval changes; option values may contain `name`. Every `go` gets exactly one `bestmove`, also when `setoption`, `position`, `go`, `ucinewgame`, `bench` or `quit` ends the search.
- Search: draws (50 moves, repetition, no mating material) are checked before the quiescence search; the quiescence search knows stalemate and material draws and tries knight promotions; a mate given by the 100th half-move is mate, not a 50-move draw; no TT stores from half-move 90; null-move pruning not against mate scores; no re-search after a stop; an aspiration fail-high move is kept on timeout; root static eval with correction history; SEE values en passant.
- Board: the en-passant square is set only when the capture is legal (pinned takers too), in make/unmake and FEN; FEN rejects impossible piece counts; MoveList push is bounds-checked.
- Datagen: seed and thread are hashed into the RNG start (neighbouring seeds replayed each other's games); refuses to append to an existing file; openings within 400 cp, draw adjudication at 20 cp; `--book` start positions (FEN or EPD).
- Trainer: output bias clipped; `--val-data` (fixed validation set), `--max-score` and `--endgame-keep` thinning; positions of the training set that are also in the validation set are dropped (abort above 5 %).
- SPRT 8+0.08 non-regression [−8, 0] vs main (r54): −0.1 ± 4.0 Elo, H1 after 11,684 games (2026-12-18). The fixes alone vs r52: −0.2 ± 3.9 Elo, H1 after 11,986 games.

### TT buckets (bench 411887 → 411964; handcrafted build 618170 → 643563)
- The transposition table stores two entries per 32-byte bucket: slot 0 keeps the deeper entry (replaced by a new search or an entry at least as deep), slot 1 always takes the rest, so qsearch and shallow entries no longer push out deep ones. SPRT 8+0.08 with Hash 2 MB (so the table fills up): +10.7 ± 7.9 Elo, H1 after 3056 games (2026-12-17). The gain at larger hash sizes is not measured.

### Data generation and trainer fixes (bench unchanged, 411887 / 618170)
- Datagen draws the soft node limit per move from ±30 % around `--nodes` (was used for the gen-2 data but had stayed on a side branch).
- The trainer validates on 20 contiguous blocks of whole games instead of a random position split. The old split put positions of training games into the validation set, so validation loss could not show overfitting (it hid an 8-king-bucket net that was 77 Elo weaker).

### Quiescence: evasions in check, corrected stand pat, queen promotions, TT (bench 408129 → 411887; handcrafted build 497765 → 618170)
- In check the quiescence search no longer stands pat: it searches every evasion and scores mate when there is none. The stand pat gets the pawn-structure correction, quiet queen promotions count as noisy moves, and the TT is probed and written at depth 0 (TT move first; a depth-0 entry never evicts a deeper one of the current search). SPRT 8+0.08: +16.6 ± 10.6 Elo, H1 after 1744 games (2026-12-17). Without the TT part the change was neutral (+1.5 ± 9.5 after 2100 games, stopped).

### gen-2 net (bench 240761 → 408129; handcrafted build unchanged, 497765)
- New default net `nets/aqueval-gen2-047f7f23.nnue`, same architecture (768→256)x2→1 SCReLU, trained 40 epochs on 116.5 M positions from gen-1 self-play datagen (node jitter ±30 %). SPRT 8+0.08: +32.0 ± 15.6 Elo, H1 after 860 games (2026-12-17).

### LMR at cut nodes (bench 326483 → 240761; handcrafted build 582382 → 497765)
- The search now carries a cut-node flag (nodes expected to fail high); late quiet moves there are reduced one ply more. SPRT 8+0.08: +11.5 ± 8.2 Elo, H1 after 2702 games (2026-12-15).

### Internal iterative reduction (bench 680520 → 326483; handcrafted build 912599 → 582382)
- Nodes at depth ≥ 4 without a TT move are searched one ply shallower (not in singular searches). SPRT 8+0.08: +12.2 ± 8.5 Elo, H1 after 2480 games (2026-12-15). Prompted by a CCRL live game where aqueval reached depth ~23.5 against GOOB's ~31.6 at higher nps.

### NNUE width from the net file (bench unchanged, 680520 / 912599)
- The hidden width is no longer fixed at 256: build.rs reads it off the embedded net's size, and `scripts/nnue/train.py train --hidden H` trains other widths (multiples of 16 up to 1024). Prepares gen-2 with a wider layer; the default gen-1 net stays 256 wide. Details in docs/NNUE.md.

### Contempt option (bench unchanged, 680520 / 912599)
- New UCI option `Contempt` (centipawns, −100 to 100, default 0): repetitions, the 50-move rule and stalemate score −Contempt for the side to move at the root instead of 0. Default 0 searches exactly as before.
- Meant for the Lichess bot, which sets it per game from the rating difference. Not SPRT-tested: in self-play contempt only shifts draws between the two sides.

## 1.1.0 (2026-11-08)

### OpenBench builds (no code change, bench 680520)
- `make EXE=<path>` copies the release binary to `<path>`, so an OpenBench instance can build aqueval with `make -j EXE=... EVALFILE=...`. Its client reads `Nodes searched` and `Nodes/second` from `aqueval bench` as is (checked with its parser: 680520; with the gen-0 net via `EVALFILE`, 953967).

### v1.1 gauntlet (no code change, bench 680520)
- Main `bb52cdb` (NNUE gen-1, new time management) vs SF 17, `UCI_LimitStrength` with UCI_Elo 3190, 60+0.6, Hash 16, concurrency 10, UHO_Lichess_4852_v1, on the reference machine: 1000 games, 400 points (40.0 %), −70.4 ± 14.9 Elo, so about **3120** (v1.0: ~2980 vs UCI_Elo 2900 on a cloud server). An estimate against limited Stockfish, not a CCRL rating.
- No crashes, time losses or illegal moves. All 31,982 "bestmove does not match the last PV" warnings came from Stockfish, none from aqueval (P2-04).

### NNUE gen-1 net as default (bench 953967 → 680520; handcrafted build unchanged, 912599)
- `nets/aqueval-gen1-7ae6f8c0.nnue` replaces gen-0 as the embedded net: same architecture and training settings, trained on 104.6 M positions from 1.03 M games of gen-0 self-play (seed 2, 5000 nodes). Details in AGENTS.md (NNUE).
- SPRT vs gen-0 at 8+0.08, both on main `a68ff26`: H1, +294 ± 47 (nElo +501 ± 51), 180 games, 0 time losses. Self-play exaggerates; no gauntlet yet.
- The gen-0 net stays in `nets/`; `EVALFILE=nets/aqueval-gen0-74884169.nnue` builds the old one.

### Time management: best-move stability, single legal move, half-clock cap (bench unchanged, 953967 / 912599)
- From depth 6 the soft limit scales with how many iterations in a row kept the same best move: 250 %, 120 %, 90 %, 80 %, 75 % (never above the hard limit). A best move that keeps changing gets more time, a settled one less.
- With one legal move the engine answers after the first iteration.
- One move never takes more than half the remaining time (was 80 %), so low clocks with an increment no longer spiral.
- SPRT at 20+0.2 vs main: H1, +11.3 ± 8.1 (nElo +18.3 ± 13.1), 2712 games, 0 time losses (cloud server, 16 dedicated vCPUs). Bench searches to a fixed depth, so its signature does not change.

### Real pondering (P2-03; bench unchanged, 953967 / 912599)
- `ponderhit` no longer stops the search and moves at once: the search goes on, and the time limits from `go ponder` start counting at `ponderhit`, so the time spent pondering is free. `stop` during pondering still answers at once.
- `bestmove` now names the expected reply from the TT (`bestmove e2e4 ponder e7e5`), which GUIs and lichess-bot need to ponder at all. The engine announces `option name Ponder`.
- Searches without `go ponder` are unchanged.

### PV line for the best move of an aborted iteration (P2-04; bench unchanged, 953967)
- When a stopped iteration changes the best move, the engine now prints an `info … pv` line for it before `bestmove`, so `bestmove` always starts the last PV (fastchess warned 151 times about this in the v1.0 gauntlet). Output only; the move played is the same as in 1.0.0.

## 1.0.0 (2026-11-06)

### Renamed to aqueval (bench unchanged, 953967 / 912599)
- The project is now aqueval; the engine is aqueval chess and reports `id name aqueval 1.0.0` and `id author Deniz`. Crate and binary are `aqueval`, release archives `aqueval-<tag>-<platform>`.
- The net file is now `nets/aqueval-gen0-74884169.nnue` (same net, same sha256). `QUANT_NO_AVX2` is now `AQUEVAL_NO_AVX2`.

### v1.0 stability gauntlet and Hash tests (no code change, bench 953967)
- Run on a cloud server with 16 dedicated vCPUs instead of the reference machine, with main `9cc1e5f` (NNUE gen-0), built and bench-checked there (953967). 3.7 (`r37-lmr`) failed its SPRT, so it is not in v1.0.
- Gauntlet vs SF 17, `UCI_LimitStrength` with UCI_Elo 2900, 60+0.6, Hash 16, concurrency 16, UHO_Lichess_4852_v1: 1000 games, 613.5 points (61.4 %), +80.3 ± 17.9 Elo, so about **2980**. Like the earlier gauntlets, this is an estimate against limited Stockfish, not a CCRL rating.
- Hash 1, 16, 256 and 1024 MB: 200 games each at 10+0.1, main against itself at the same Hash, concurrency 15.
- All 1800 games ended normally: no crashes, no time losses, no illegal moves. fastchess warned 151 times in the gauntlet that Quant's `bestmove` differed from the start of its last printed PV, a cosmetic message.

### History tables kept across moves (bench unchanged, 953967 / 912599)
- Killers, butterfly, continuation, counter-move and correction tables now live with the TT between `go` commands of a game instead of starting empty each move. At each new `go` butterfly and continuation history are halved and killers cleared. `ucinewgame`, a new Hash size and each datagen game start fresh. Bench searches every position with a fresh TT, so its signature does not change.

### Butterfly history with gravity and malus (bench 1027683 → 953967; handcrafted build 1116769 → 912599)
- On a quiet beta cutoff the move gets `min(16 · depth², 1200)` and every quiet tried before it the same as a malus, with gravity (`h += b − h·|b| / 16384`) instead of the old `+depth²` capped at 700,000. Tables are still reset every `go`; keeping them across moves is a separate test.

### Multicut from the singular search (bench 1004476 → 1027683; handcrafted build 1177704 → 1116769)
- When the singular search (TT move excluded) still reaches `singular_beta` and `singular_beta ≥ beta`, at least two moves fail high: the node returns `singular_beta` without searching the TT move.

### Singular extensions (bench 547732 → 1004476; handcrafted build 1032928 → 1177704)
- When the TT move has a lower-bound or exact entry at least depth − 3 deep (depth ≥ 8, non-mate score, ply < 2 · iteration depth), the other moves are searched at half depth against `tt_score − 2 · depth` with the TT move excluded. If they all fail low, the TT move is extended by one ply. Searches with an excluded move skip TT cutoffs, null move pruning, TT stores and correction-history updates.

### Late move reductions from a fixed table (bench unchanged, 547732 / 1032928)
- `src/search/lmr.rs` holds the reductions as integer thresholds generated once from the old `0.75 + ln d · ln i / 2.25` formula, so no platform's `f64::ln` can change the search and the bench works as a cross-platform checksum. A test checks the table against the formula on x86-64 Linux. That was the only floating point in the search; NPS output and datagen's result field (exactly 0, 0.5 or 1) do not affect it.

### NNUE gen-0 as the default build (bench 1032928 → 547732)
- **Net:** `nets/quant-gen0-74884169.nnue` (sha256 `748841698123d80a1cbca77191e64904a35c5529babbc3e0c92bb8c6072108e8`), embedded by `cargo build`. From this entry on, every build embeds this net until a later entry names another one.
- **Why the bench changes:** the search now evaluates with the net instead of the handcrafted eval, so it visits different nodes. 547732 is the default build; `--no-default-features` (handcrafted eval only) keeps 1032928.
- **Strength:** SPRT vs HCE main H1, 149.5/152 at 8+0.08; gauntlet vs SF 17 limited ~2875 (HCE ~2560).
- **Fallback:** AVX2 is detected at run time; without it the scalar kernels run (same results, about half the speed). `QUANT_NO_AVX2=1` forces them; CI runs the tests that way too. `UseNNUE false` switches to the handcrafted eval at run time.

### UCI: `bestmove 0000` without legal moves (bench unchanged)
- `Move::NULL` prints as `0000` (UCI's null move) instead of `a1a1`, e.g. when `go` is sent in a mate or stalemate position.

### FEN: reject positions where the side not to move is in check (bench unchanged, 1032928)
- `Board::from_fen` returns `InvalidPiecePlacement` for them; before, `go` on such a position panicked in the movegen. Three tests used positions of that kind (the opponent's king attacked along an open file) and now use a legal king square with the same idea.

### Time management: use the soft limit, keep aborted iterations (bench unchanged, 1032928)
- A new iteration starts while less than the soft limit has elapsed (was half of it); the hard limit still stops the search. When an iteration is aborted, its best move is kept if it already beat the aspiration window. Bench is depth-limited, so the signature does not change.

### Aspiration windows on fail-soft (bench 817175 → 1032928)
- From depth 4 the root searches a ±20 window around the last score; on a fail-low the window drops (beta to the middle, alpha below the result), on a fail-high it rises and the next try is one ply shallower (at most two). The window grows by half on every fail, and the move that failed high is searched first.

### Fail-soft search (bench 1029973 → 817175)
- Beta cutoffs, fail-lows, null move pruning (except unproven mates) and quiescence return the best score found instead of the window bound, and the TT stores it. Enabler for aspiration windows (docs/ROADMAP.md 1.4/1.5).

### Static eval correction history, pawn structure (bench 888437 → 1029973)
- Table [side][14-bit pawn-structure hash] of learned (search score − raw eval), added to the static eval used for pruning and "improving". Updated when a node's result is reliable relative to the eval (exact, or a fail-high above / fail-low below it, with a quiet or no best move), weighted by depth, clamped to ±128 cp. Reset every `go`.

### Draw hygiene (bench 888666 → 888437)
- Repetition inside the search: a single earlier occurrence on the search path (from the root on) is a draw; positions from the game before the root still need a threefold. Previously the search only scored threefold repetitions.
- No TT cutoffs at halfmove clock ≥ 90, where a stored score can miss an approaching 50-move draw.

### NNUE infrastructure (bench unchanged, 888666)
- `src/nnue/` ((768 → 256)x2 → 1 SCReLU, quantised, lazy incremental accumulators, AVX2 at run time), `search::evaluator::Evaluator`, `quant datagen`, `scripts/nnue/train.py`, netviz reads the net format. The search uses NNUE only in `--features nnue` builds with a net; the default build is unchanged. Details in docs/NNUE.md.

### Late move pruning with "improving" (bench 1387095 → 888666)
- At null-window nodes not in check with depth ≤ 6, quiet non-killer moves after the first 3 + depth² (improving) or (3 + depth²)/2 (not improving) are skipped. Earlier move-count LMP without improving lost ~21 Elo.

### "Improving" heuristic (bench 2309154 → 1387095)
- Static eval is now stored per ply; a node is improving when its eval beats the eval at our previous turn (2 plies back, or 4 if we were in check). Static eval is now computed at every node not in check.
- RFP margin 80·(depth − improving); LMR reduces one ply more when not improving; futility margin 80·depth + 80 when improving, + 40 when not.

### Continuation history, variant 2 (bench 2430886 → 2309154)
- Table [previous piece][previous to][piece][to] (flat, 2.4 MB per search, allocated once per `go`), looked up with the moves 1 and 2 plies back. A quiet cutoff gives +min(16·depth², 1200) to the cutoff move and the same malus to the quiets tried before it, with gravity at ±16384.
- Quiet ordering key: butterfly history + 2 × (both continuation scores) (variant 2; weight 1 was undecided).

### Counter move heuristic (bench 2458792 → 2430886)
- A quiet move that fails high is stored as the counter to the previous move ([previous piece][previous to-square]); it is ordered after the two killers and before history-ordered quiets.

### SEE: capture ordering and SEE pruning (bench 4533123 → 2458792)
- New `search::see::see_ge` (swap algorithm with x-rays; castling, en passant and promotions count as 0).
- Ordering: captures with SEE ≥ 0 first (MVV-LVA among them), losing captures after all quiet moves. Keys are computed once per move.
- Quiescence skips captures with SEE < 0. Main search (null-window, not in check, depth ≤ 6, after the first move) skips captures with SEE < −100·depth and quiets with SEE < −50·depth.

### Futility pruning (bench 6398189 → 4533123)
- At null-window nodes not in check with depth ≤ 4: once one move is searched, quiet non-killer moves that do not give check are skipped when static eval + 80 + 80·depth ≤ alpha. (The better of two earlier tries, +12.8 ± 8.6 but undecided at 4000 games; retested with a 20,000-game cap.)

### Bench depth 5 → 11 (bench 125351 → 6398189, no search change)
- Depth 5 was only ~125k nodes and never reached depth-6+ code paths (e.g. aspiration windows from depth 6). Depth 11 covers them: ~6.4M nodes, ~2 s on the reference machine.

### Check extensions (bench 116403 → 125351)
- A node in check searches one ply deeper (so quiescence is never entered in check). Ply is capped at 127 because extensions can lengthen lines.

### Reverse futility pruning (bench 216428 → 116403)
- At null-window nodes not in check with depth ≤ 6: return the static eval if it beats beta by 80·depth (not near mate scores). Static eval is now computed once per such node and shared with null move pruning.

### Late move reductions (bench 372854 → 216428)
- From the 4th move on, at depth ≥ 3, quiet non-killer moves that do not give check (node not in check) are searched with a null window reduced by ⌊0.75 + ln(depth)·ln(index)/2.25⌋ plies (one less at PV nodes); a reduced move that beats alpha is re-searched at full depth.

### Null move pruning (bench 481473 → 372854)
- At null-window nodes with depth ≥ 3, not in check, static eval ≥ beta, a non-pawn piece on the board and no null move just before: pass the turn and search with R = 3 + depth/4; fail high if that already beats beta.
- `Board::make_null_move` / `unmake_null_move` (clears EP, resets the halfmove clock so repetition detection never looks across it).

### Killer moves and history heuristic (bench 602730 → 481473)
- Quiet moves that cause a beta cutoff become killers for their ply (two slots) and get depth² butterfly history ([side][from][to], capped below killer scores). Order: TT move, captures (MVV-LVA), killer 1, killer 2, quiets by history.
- Startpos depth 8: 16.7M → 2.0M nodes.

### Phase 2 step 4: move ordering with TT move and MVV-LVA (bench 1400124 → 602730)
- In the tree: TT move first, then captures by MVV-LVA, then quiet moves; at the root the previous best move first, then MVV-LVA.
- Uses `sort_unstable_by_key` in the tree, which does not allocate (the stable sort used before could).

### Phase 2 step 3: transposition table (bench 1613766 → 1400124)
- Single-slot table sized by `Hash` (now clamped to the advertised 1–1024 MB), aging per `go`, mate scores stored relative to the node, cleared on `ucinewgame`, kept across moves.
- Cutoffs only at null-window nodes; stores the best move for move ordering (next step). Bench uses a fresh table per position, so the signature stays deterministic.

### Phase 2 step 2: principal variation search (bench 3701041 → 1613766)
- Iterative deepening (already present) now searches every move after the first with a null window and re-searches only when it beats alpha, at the root and in the tree. Same root scores at fixed depth, fewer nodes.

### Phase 2 step 1: tapered evaluation with piece-square tables (bench 3251662 → 3701041)
- Middlegame/endgame material and piece-square values blended by game phase (N=B=1, R=2, Q=4, max 24). Tables are built from simple shapes: centrality for minor pieces/queen/endgame king, pawn advancement, rook on 7th, castled king shelter.
- Tests: colour-flip symmetry, central knight > rim knight, advanced pawn bonus.

### Quiescence search: score no longer flips with depth (bench 782700 → 3251662)
- Cause: not a negamax sign error (eval is already side-to-move relative), but the horizon effect of a material-only search without quiescence: at odd depths the side to move made the last capture (+1.00), at even depths the opponent did (−1.00).
- Fix: captures-only quiescence search with stand-pat and MVV-LVA ordering at depth 0.
- Bench changes because leaf nodes now run quiescence (more nodes per depth). Bench time ~1.2 s.
- Tests: startpos scores `cp 0` at depths 1–5; a queen-up position scores positive for White to move and negative for Black to move.

### Time management fix (bench unchanged: 782700)
- New UCI option `Move Overhead` (default 30 ms, 0–5000), subtracted from wtime/btime/movetime before allocating.
- Hard limit is capped at 80% of the remaining time (after overhead) whatever increment or movestogo say.
- No new iteration once half the soft limit is used, so moves no longer overrun their budget by a whole iteration.
- Tests: hard limit vs remaining time; UCI subprocess sends bestmove in time with wtime 500/100/20.

## 0.1.0 — Phase 1: Foundation (2026-10-17)

**Bench signature: 782700** (six standard positions, depth 5; first signature)

**Perft 6 startpos:** 119,060,324 nodes
- bulk counting: 851 ms, ~140 Mnps
- without bulk counting: 4.20 s, ~28 Mnps

Contents:
- Bitboard board (LERF), FEN parsing/serialisation, Zobrist hashing, hash history and halfmove clock.
- Fancy magic slider attacks with embedded constants; legal move generation with pins, check evasions, EP discovered-check handling; make/unmake with incremental hash.
- Perft with and without bulk counting, divide, six standard validation positions.
- UCI: `uci`, `isready`, `setoption` (Hash, Threads), `ucinewgame`, `position`, `go` (wtime/btime/winc/binc/movestogo/movetime/depth/nodes/infinite/ponder/perft), `stop`, `ponderhit`, `quit`, `bench`.
- Basic search: iterative-deepening alpha-beta, material eval, soft/hard time limits, `info` output.
- `bench` command; tests: perft suites, movegen edge cases, 10k random positions against shakmaty (move lists and perft 2), UCI subprocess tests, bench determinism.
- Tooling: Makefile, `scripts/run_sprt.sh` (fastchess), GitHub Actions CI.

Fixes during code review (no bench change):
- `ponderhit` no longer leaves the engine waiting for `stop` without moving.
- `position fen` rejects positions without exactly one king per side, pawns on rank 1/8 or an impossible EP square, and drops castling rights whose king or rook is not at home (previously a crash or invented moves).

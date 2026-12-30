use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use aqueval::uci::run_uci;

/// Helper to run synchronous UCI commands in-process with a mock reader and writer.
fn run_uci_in_process(input: &str) -> String {
    let output = Arc::new(Mutex::new(Vec::new()));
    let reader = std::io::Cursor::new(input.as_bytes().to_vec());
    run_uci(reader, output.clone());
    let bytes = output.lock().unwrap().clone();
    String::from_utf8(bytes).expect("Valid UTF-8 output")
}

/// Helper managing an interactive UCI subprocess session.
struct UciSession {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
}

impl UciSession {
    fn start() -> Self {
        let bin_path = env!("CARGO_BIN_EXE_aqueval");
        let mut child = Command::new(bin_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("Failed to start aqueval binary");

        let stdin = child.stdin.take().expect("Failed to open stdin");
        let stdout = child.stdout.take().expect("Failed to open stdout");
        let reader = BufReader::new(stdout);

        Self {
            child,
            stdin,
            reader,
        }
    }

    fn send(&mut self, cmd: &str) {
        writeln!(self.stdin, "{}", cmd).unwrap();
        self.stdin.flush().unwrap();
    }

    fn read_line(&mut self) -> String {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        line.trim().to_string()
    }

    fn read_until_match<F: Fn(&str) -> bool>(&mut self, predicate: F) -> String {
        loop {
            let line = self.read_line();
            if predicate(&line) {
                return line;
            }
        }
    }

    fn read_until_bestmove(&mut self) -> (Vec<String>, String) {
        let mut lines = Vec::new();
        loop {
            let line = self.read_line();
            if let Some(stripped) = line.strip_prefix("bestmove ") {
                let bm = stripped.trim().to_string();
                return (lines, bm);
            }
            lines.push(line);
        }
    }

    fn quit(mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.child.wait();
    }
}

#[test]
fn test_uci_handshake() {
    let out = run_uci_in_process("uci\nquit\n");
    assert!(out.contains(concat!("id name aqueval ", env!("CARGO_PKG_VERSION"))), "Missing engine name: {out}");
    assert!(out.contains("id author Deniz"), "Missing author: {out}");
    assert!(out.contains("option name Hash"), "Missing Hash option: {out}");
    assert!(out.contains("option name Threads"), "Missing Threads option: {out}");
    assert!(out.contains("uciok"), "Missing uciok: {out}");
}

#[test]
fn test_isready() {
    let out = run_uci_in_process("isready\nquit\n");
    assert!(out.contains("readyok"), "Missing readyok: {out}");
}

#[test]
fn test_setoption_case_insensitive() {
    let script = "uci\nsetoption name Hash value 64\nsetoption name hash value 32\nsetoption name Threads value 1\nisready\nquit\n";
    let out = run_uci_in_process(script);
    assert!(out.contains("readyok"), "Must answer readyok after setoption: {out}");
}

#[test]
fn test_position_and_go_depth() {
    let mut session = UciSession::start();
    session.send("uci");
    session.read_until_match(|l| l == "uciok");

    session.send("position startpos moves e2e4 e7e5");
    session.send("go depth 2");

    let (lines, bestmove) = session.read_until_bestmove();
    session.quit();

    assert!(lines.iter().any(|l| l.contains("info depth 1")), "Missing depth 1 info: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("info depth 2")), "Missing depth 2 info: {lines:?}");
    assert!(!bestmove.is_empty(), "Bestmove must not be empty");
}

#[test]
fn test_position_fen_tactical_capture() {
    let mut session = UciSession::start();
    session.send("position fen 4k3/8/8/4q3/8/8/4Q3/3K4 w - - 0 1");
    session.send("go depth 2");

    let (_, bestmove) = session.read_until_bestmove();
    session.quit();

    // The line may go on with `ponder <reply>`.
    assert_eq!(bestmove.split_whitespace().next(), Some("e2e5"), "Engine must capture hanging queen with e2e5");
}

#[test]
fn test_go_perft_divide() {
    let script = "position startpos\ngo perft 2\nquit\n";
    let out = run_uci_in_process(script);
    assert!(out.contains("a2a3: 20"), "Missing divide move a2a3: {out}");
    assert!(out.contains("Nodes searched: 400"), "Missing perft total 400: {out}");
    assert!(!out.contains("bestmove"), "perft command must not output bestmove: {out}");
}

#[test]
fn test_ucinewgame_resets_board() {
    let mut session = UciSession::start();
    session.send("position startpos moves e2e4");
    session.send("ucinewgame");
    session.send("isready");
    session.read_until_match(|l| l == "readyok");

    session.send("go depth 1");
    let (_, bestmove) = session.read_until_bestmove();
    session.quit();

    assert!(!bestmove.is_empty());
}

#[test]
fn test_whitespace_and_unknown_token_tolerance() {
    let script = "   \t  unknown_command_prefix   isready   \t \nquit\n";
    let out = run_uci_in_process(script);
    assert!(out.contains("readyok"), "Must tolerate leading whitespace/unknown tokens: {out}");
}

#[test]
fn test_stop_when_idle_is_silent_noop() {
    let script = "stop\nisready\nquit\n";
    let out = run_uci_in_process(script);
    assert!(out.contains("readyok"), "Must answer readyok: {out}");
    assert!(!out.contains("bestmove"), "Stop when idle must not emit bestmove: {out}");
}

#[test]
fn test_bench_via_uci() {
    let script = "bench 2\nquit\n";
    let out = run_uci_in_process(script);
    assert!(out.contains("Nodes searched  :"), "Missing bench nodes searched: {out}");
    assert!(out.contains("Nodes/second    :"), "Missing bench nps: {out}");
}

#[test]
fn test_subprocess_go_infinite_and_stop() {
    let mut session = UciSession::start();
    session.send("uci");
    session.read_until_match(|l| l == "uciok");

    session.send("position startpos");
    session.send("go infinite");

    // Wait 150ms while search is running
    thread::sleep(Duration::from_millis(150));

    // Non-blocking isready test
    session.send("isready");
    let ready_res = session.read_until_match(|l| l == "readyok");
    assert_eq!(ready_res, "readyok");

    // Send stop
    session.send("stop");
    let (_, bestmove) = session.read_until_bestmove();
    session.quit();

    assert!(!bestmove.is_empty(), "Must emit bestmove after stop");
}

#[test]
fn test_subprocess_go_ponder_and_stop() {
    let mut session = UciSession::start();
    session.send("uci");
    session.read_until_match(|l| l == "uciok");

    session.send("position startpos");
    session.send("go ponder");

    thread::sleep(Duration::from_millis(150));

    session.send("isready");
    let ready_res = session.read_until_match(|l| l == "readyok");
    assert_eq!(ready_res, "readyok");

    session.send("stop");
    let (_, bestmove) = session.read_until_bestmove();
    session.quit();

    assert!(!bestmove.is_empty(), "Must emit bestmove after stop on ponder");
}

#[test]
fn test_subprocess_ponderhit_keeps_searching_on_the_clock() {
    let mut session = UciSession::start();
    session.send("position startpos moves e2e4 e7e5");
    session.send("go ponder wtime 10000 btime 10000");
    thread::sleep(Duration::from_millis(300));
    let start = std::time::Instant::now();
    session.send("ponderhit");
    let (_, bestmove) = session.read_until_bestmove();
    let elapsed = start.elapsed().as_millis() as u64;
    session.quit();
    // ponderhit starts the clock from `go ponder`: the engine searches on (it used to move at
    // once), but stays well inside the 10 s it was given. A settled best move with most of the
    // nodes may be played after 74 ms: 10 s / 40 moves · 0.8 · 75 % · 50 %.
    assert!((50..10_000).contains(&elapsed), "bestmove {elapsed} ms after ponderhit");
    // The reply comes from the TT and can be missing after a collision; when present it follows `ponder`.
    let tokens: Vec<&str> = bestmove.split_whitespace().collect();
    assert!(tokens.len() == 1 || (tokens.len() == 3 && tokens[1] == "ponder"), "bad bestmove line: {bestmove}");
}

#[test]
fn test_subprocess_low_time_bestmove_in_time() {
    let mut session = UciSession::start();
    session.send("isready");
    session.read_until_match(|l| l == "readyok");

    // OS scheduling slack: with every core busy (SPRT running), pipe and thread wake-ups alone
    // can take tens of ms. The bug this guards against overran the clock by seconds.
    const SLACK_MS: u64 = 150;
    // Kiwipete: wide tree, so the search would overrun any limit it does not enforce.
    let kiwipete = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R";
    for (side, time) in [("w", 500u64), ("w", 100), ("w", 20), ("b", 20)] {
        session.send(&format!("position fen {kiwipete} {side} KQkq - 0 1"));
        let start = std::time::Instant::now();
        session.send(&format!("go wtime {time} btime {time}"));
        let (_, bestmove) = session.read_until_bestmove();
        let elapsed = start.elapsed().as_millis() as u64;
        assert!(elapsed < time + SLACK_MS, "{side} wtime/btime {time}: bestmove after {elapsed} ms");
        assert_ne!(bestmove, "0000");
    }

    // Large increment and movestogo 1 must not push the search past the clock either.
    session.send(&format!("position fen {kiwipete} w KQkq - 0 1"));
    let start = std::time::Instant::now();
    session.send("go wtime 300 btime 300 winc 5000 binc 5000 movestogo 1");
    session.read_until_bestmove();
    assert!((start.elapsed().as_millis() as u64) < 300 + SLACK_MS);
    session.quit();
}

#[test]
fn test_subprocess_single_legal_move_answers_at_once() {
    let mut session = UciSession::start();
    // White is in check from the rook on a1 and Kh2 is the only move.
    session.send("position fen 7k/8/8/8/8/8/6P1/r6K w - - 0 1");
    let start = std::time::Instant::now();
    session.send("go wtime 60000 btime 60000");
    let (_, bestmove) = session.read_until_bestmove();
    let elapsed = start.elapsed().as_millis() as u64;
    session.quit();
    assert_eq!(bestmove.split_whitespace().next(), Some("h1h2"));
    assert!(elapsed < 500, "single legal move took {elapsed} ms");
}

#[test]
fn test_subprocess_bestmove_starts_last_pv() {
    // In a fresh process, v1.0 changed its best move inside the depth-11 iteration that
    // `go nodes 11000` aborts and sent bestmove without a matching info line (P2-04).
    for nodes in [11000, 30000, 110500] {
        let mut session = UciSession::start();
        session.send("position startpos");
        session.send(&format!("go nodes {nodes}"));
        let (lines, bestmove) = session.read_until_bestmove();
        session.quit();
        let last_pv = lines
            .iter()
            .rev()
            .find_map(|l| l.split(" pv ").nth(1))
            .and_then(|pv| pv.split_whitespace().next());
        assert_eq!(last_pv, bestmove.split_whitespace().next(), "go nodes {nodes}: bestmove must start the last PV");
    }
}

#[test]
fn test_subprocess_contempt_scores_draws() {
    // After Nf3 Nf6 Ng1, Black's Ng8 repeats the first position a third time. Black lacks the h-pawn:
    // that offsets the two moves White wasted, so a normal move is worth far less than 100 either way.
    let moves = "position fen rnbqkbnr/ppppppp1/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1 moves g1f3 g8f6 f3g1 f6g8 g1f3 g8f6 f3g1";
    let run = |contempt: i32| {
        let mut session = UciSession::start();
        session.send(&format!("setoption name Contempt value {contempt}"));
        session.send(moves);
        session.send("go depth 6");
        let (lines, bestmove) = session.read_until_bestmove();
        session.quit();
        let score = lines.iter().rev().find_map(|l| l.split(" score cp ").nth(1)?.split_whitespace().next()?.parse::<i32>().ok());
        (bestmove.split_whitespace().next().unwrap_or("").to_string(), score)
    };
    // A negative contempt makes the draw worth +100 for Black, more than any normal move.
    // Draws carry a noise of one centipawn (`draw_score`).
    let (best, score) = run(-100);
    assert_eq!(best, "f6g8");
    assert!((99..=101).contains(&score.unwrap()), "draw scored {score:?}");
    // A positive contempt makes Black avoid it.
    assert_ne!(run(100).0, "f6g8");
}

#[test]
fn test_subprocess_command_during_search_still_gets_one_bestmove() {
    // A command that ends a running search (here setoption) must not swallow its bestmove,
    // and the later `stop` must not add a second one.
    for go in ["go infinite", "go ponder wtime 10000 btime 10000"] {
        let mut session = UciSession::start();
        session.send("position startpos");
        session.send(go);
        thread::sleep(Duration::from_millis(200));
        session.send("setoption name Hash value 32");
        session.send("stop");
        session.send("isready");
        let mut bestmoves = 0;
        loop {
            let line = session.read_line();
            if line.starts_with("bestmove ") {
                bestmoves += 1;
            }
            if line == "readyok" {
                break;
            }
        }
        session.quit();
        assert_eq!(bestmoves, 1, "{go}: expected exactly one bestmove");
    }
}

/// Feeds `input` to the binary; returns its output and exit code.
fn run_binary(input: &str) -> (String, Option<i32>) {
    let mut session = UciSession::start();
    session.send(input);
    let mut out = String::new();
    std::io::Read::read_to_string(&mut session.reader, &mut out).unwrap();
    (out, session.child.wait().unwrap().code())
}

#[test]
fn test_subprocess_unloadable_evalfile_never_searches() {
    for cmd in ["go depth 1", "bench 1", "eval"] {
        let (out, code) = run_binary(&format!("setoption name EvalFile value /nonexistent.nnue\n{cmd}"));
        assert!(out.contains("ERROR: EvalFile could not be loaded"), "{cmd}: {out}");
        assert!(!out.contains("bestmove") && !out.contains("Nodes searched"), "{cmd}: {out}");
        assert_eq!(code, Some(1), "{cmd}");
    }
}

#[test]
fn test_subprocess_valid_evalfile_clears_the_error() {
    let mut session = UciSession::start();
    session.send("setoption name EvalFile value /nonexistent.nnue\nsetoption name EvalFile value <embedded>\ngo depth 1");
    while !session.read_line().starts_with("bestmove") {}
    session.send("quit");
    assert!(session.child.wait().unwrap().success());
}

/// A script's pipe ends without `quit`: a bounded search still answers, an endless one is stopped.
#[test]
fn test_end_of_input_still_answers() {
    for go in ["go depth 6", "go infinite", "go", "go ponder wtime 1000 btime 1000"] {
        let out = run_uci_in_process(&format!("position startpos\n{go}\n"));
        assert_eq!(out.matches("bestmove ").count(), 1, "{go}: {out}");
        assert!(go != "go depth 6" || out.contains("info depth 6 "), "{out}");
    }
}

/// `eval` prints the net's value and the one the search uses; they differ with few pieces left.
#[test]
fn test_eval_prints_the_damped_value_too() {
    let cp = |fen: &str| -> Vec<i32> {
        let out = run_uci_in_process(&format!("position fen {fen}\neval\nquit\n"));
        out.lines().filter_map(|l| l.split("eval: ").nth(1)?.strip_suffix(" cp")?.parse().ok()).collect()
    };
    let full = cp("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKB1R w KQkq - 0 1");
    assert_eq!((full.len(), full[0]), (2, full[1]));
    let few = cp("4k3/8/8/8/8/8/4P3/4K3 w - - 0 1");
    assert_eq!(few[1], few[0] * 172 / 256);
}

/// Searching on with the old position without a word would look like a normal answer to the new one.
#[test]
fn test_bad_position_is_reported() {
    let out = run_uci_in_process("position fen 8/8/8/8/8/8/8/8 w - - 0 1\nquit\n");
    assert!(out.contains("info string ERROR: ") && out.contains("previous position kept"), "{out}");
    let out = run_uci_in_process("position startpos moves e2e4 e7e5 e1e3 g8f6\nquit\n");
    assert!(out.contains("info string ERROR: illegal move e1e3"), "{out}");
    let out = run_uci_in_process("position startpos moves e2e4 e7e5\nposition fen 4k3/8/8/8/8/8/8/4K2R w K - 0 1 moves e1g1\nquit\n");
    assert!(!out.contains("ERROR"), "{out}");
}

/// The PV starts with the best move, is legal throughout and stops at a draw.
#[test]
fn test_pv_line_is_legal() {
    use aqueval::board::Board;
    use aqueval::movegen::types::MoveList;
    for fen in [
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "8/8/4k3/8/8/4K3/4R3/8 w - - 85 80",
    ] {
        let mut session = UciSession::start();
        session.send(&format!("position fen {fen}"));
        session.send("go depth 9");
        let (lines, bestmove) = session.read_until_bestmove();
        session.quit();
        let pvs: Vec<&str> = lines.iter().filter_map(|l| l.split(" pv ").nth(1)).collect();
        assert_eq!(pvs.last().unwrap().split(' ').next(), bestmove.split(' ').next());
        assert!(pvs.iter().any(|pv| pv.contains(' ')), "only single-move PVs: {pvs:?}");
        for pv in pvs {
            let mut board = Board::from_fen(fen).unwrap();
            for mv in pv.split(' ') {
                assert!(board.halfmove_clock < 100 && !board.is_repetition(), "PV goes on after a draw: {pv}");
                let mut moves = MoveList::new();
                board.generate_legal_moves(&mut moves);
                let m = moves.as_slice().iter().copied().find(|m| m.to_uci() == mv);
                board.make_move(m.unwrap_or_else(|| panic!("illegal {mv} in PV {pv}")));
            }
        }
    }
}

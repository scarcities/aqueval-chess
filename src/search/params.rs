//! Search constants that SPSA may tune. A normal build folds each into a constant (same code,
//! same bench as before). With the `tune` feature each becomes a UCI spin option
//! (`setoption name <NAME> value <v>`), read through a relaxed atomic.

macro_rules! tunables {
    ($($name:ident = $def:expr, $min:expr, $max:expr;)*) => {
        #[cfg(feature = "tune")]
        mod store {
            use std::sync::atomic::AtomicI32;
            $(pub static $name: AtomicI32 = AtomicI32::new($def);)*
        }

        $(
            #[allow(non_snake_case)]
            #[inline(always)]
            pub fn $name() -> i32 {
                #[cfg(feature = "tune")]
                { store::$name.load(std::sync::atomic::Ordering::Relaxed) }
                #[cfg(not(feature = "tune"))]
                { $def }
            }
        )*

        /// (name, default, min, max) of every tunable.
        #[allow(dead_code)]
        pub const LIST: &[(&str, i32, i32, i32)] = &[$((stringify!($name), $def, $min, $max)),*];

        /// Sets a tunable by its name (case-insensitive), clamped to its range. False if unknown.
        #[cfg(feature = "tune")]
        pub fn set(name: &str, v: i32) -> bool {
            $(
                if name.eq_ignore_ascii_case(stringify!($name)) {
                    store::$name.store(v.clamp($min, $max), std::sync::atomic::Ordering::Relaxed);
                    return true;
                }
            )*
            false
        }
    };
}

tunables! {
    // Reverse futility pruning: depth limit and margin per ply.
    RFP_DEPTH = 6, 3, 10;
    RFP_MARGIN = 86, 30, 160;
    // Null move: reduction 3 + depth / NMP_DIV (base fixed at 3), plus up to 3 by the eval's lead over beta.
    NMP_DIV = 3, 2, 8;
    // Late move pruning: quiet moves after LMP_BASE + depth², or LMP_BASE + depth² / 4 when not improving.
    LMP_DEPTH = 10, 3, 14;
    LMP_BASE = 3, 1, 8;
    // SEE pruning margins per ply (captures, quiet moves), negative.
    SEE_DEPTH = 6, 3, 10;
    SEE_CAPTURE = -146, -300, -30;
    SEE_QUIET = -75, -200, -10;
    // Futility pruning: static eval + FUT_MARGIN·depth + (improving ? FUT_IMPROVING : FUT_OTHER) ≤ alpha.
    FUT_DEPTH = 4, 2, 8;
    FUT_MARGIN = 79, 30, 160;
    FUT_IMPROVING = 83, 0, 200;
    FUT_OTHER = 47, 0, 150;
    // Singular extension: depth from SE_DEPTH, margin SE_MARGIN·depth.
    SE_DEPTH = 8, 5, 12;
    SE_MARGIN = 2, 1, 5;
    // History bonus HIST_MUL·depth − HIST_SUB, capped at HIST_MAX.
    HIST_MUL = 260, 60, 400;
    HIST_SUB = 120, 0, 300;
    HIST_MAX = 1800, 400, 3000;
    // Aspiration window half-width at the start.
    ASP_DELTA = 20, 8, 60;
    // Internal iterative reduction from this depth.
    IIR_DEPTH = 4, 2, 8;
}

#[cfg(test)]
mod tests {
    #[test]
    fn defaults_inside_ranges() {
        for &(name, def, min, max) in super::LIST {
            assert!(min <= def && def <= max, "{name}: {def} not in [{min}, {max}]");
        }
    }

    #[cfg(feature = "tune")]
    #[test]
    fn set_clamps_and_rejects_unknown() {
        assert!(super::set("ASP_DELTA", 1000));
        assert_eq!(super::ASP_DELTA(), 60);
        assert!(super::set("asp_delta", 20));
        assert_eq!(super::ASP_DELTA(), 20);
        assert!(!super::set("NO_SUCH", 1));
    }
}

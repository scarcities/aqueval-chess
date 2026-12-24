use std::io::Write;

/// Upper bound of the `Threads` option.
const MAX_THREADS: usize = 256;

/// Engine configurable options adhering to UCI specification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UciOptions {
    pub hash_mb: usize,
    pub threads: usize,
    pub move_overhead_ms: u64,
    pub contempt: i32,
    /// Why the last `EvalFile` could not be loaded; cleared by the next one that loads.
    pub eval_file_error: Option<String>,
}

impl Default for UciOptions {
    fn default() -> Self {
        Self {
            hash_mb: 16,
            threads: 1,
            move_overhead_ms: 30,
            contempt: 0,
            eval_file_error: None,
        }
    }
}

impl UciOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Configures an option by name and optional value.
    /// Name comparison is strictly case-insensitive.
    /// Returns a message for the GUI (`info string`) when the option reports something.
    pub fn set_option(&mut self, name: &str, value: Option<&str>) -> Option<String> {
        let name_lower = name.trim().to_ascii_lowercase();
        match name_lower.as_str() {
            "hash" => {
                if let Some(val_str) = value {
                    if let Ok(val) = val_str.trim().parse::<usize>() {
                        self.hash_mb = val.clamp(1, 1024);
                    }
                }
            }
            "threads" => {
                if let Some(val_str) = value {
                    if let Ok(val) = val_str.trim().parse::<usize>() {
                        self.threads = val.clamp(1, MAX_THREADS);
                    }
                }
            }
            "move overhead" => {
                if let Some(val) = value.and_then(|v| v.trim().parse::<u64>().ok()) {
                    self.move_overhead_ms = val.min(5000);
                }
            }
            "contempt" => {
                if let Some(val) = value.and_then(|v| v.trim().parse::<i32>().ok()) {
                    self.contempt = val.clamp(-100, 100);
                }
            }
            #[cfg(feature = "nnue")]
            "evalfile" => {
                let path = value.unwrap_or("").trim();
                self.eval_file_error = crate::nnue::load_eval_file(path).err();
                return Some(match &self.eval_file_error {
                    None => format!("NNUE net loaded: {}", if path.is_empty() { "<embedded>" } else { path }),
                    Some(e) => format!("ERROR: NNUE net not loaded: {e}"),
                });
            }
            #[cfg(feature = "nnue")]
            "usennue" => {
                crate::nnue::set_enabled(value.is_some_and(|v| v.trim().eq_ignore_ascii_case("true")));
            }
            #[cfg(feature = "tune")]
            other if value.and_then(|v| v.trim().parse::<i32>().ok()).is_some_and(|v| crate::search::params::set(other, v)) => {}
            _ => {
                // Ignore unknown options gracefully per UCI specification
            }
        }
        None
    }

    /// Prints available options during the `uci` handshake.
    pub fn print_options<W: Write>(&self, writer: &mut W) -> std::io::Result<()> {
        writeln!(writer, "option name Hash type spin default 16 min 1 max 1024")?;
        writeln!(writer, "option name Threads type spin default 1 min 1 max {MAX_THREADS}")?;
        writeln!(writer, "option name Move Overhead type spin default 30 min 0 max 5000")?;
        writeln!(writer, "option name Contempt type spin default 0 min -100 max 100")?;
        // The GUI sends `go ponder` only when this is on; the engine needs no setting of its own.
        writeln!(writer, "option name Ponder type check default false")?;
        #[cfg(feature = "nnue")]
        {
            writeln!(writer, "option name EvalFile type string default <embedded>")?;
            writeln!(writer, "option name UseNNUE type check default true")?;
        }
        #[cfg(feature = "tune")]
        for (name, def, min, max) in crate::search::params::LIST {
            writeln!(writer, "option name {name} type spin default {def} min {min} max {max}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_options() {
        let opts = UciOptions::default();
        assert_eq!(opts.hash_mb, 16);
        assert_eq!(opts.threads, 1);
    }

    #[test]
    fn test_set_option_case_insensitive() {
        let mut opts = UciOptions::default();
        opts.set_option("HASH", Some("64"));
        assert_eq!(opts.hash_mb, 64);

        opts.set_option("hAsH", Some("128"));
        assert_eq!(opts.hash_mb, 128);

        opts.set_option("THREADS", Some("4"));
        assert_eq!(opts.threads, 4);
        opts.set_option("threads", Some("0"));
        assert_eq!(opts.threads, 1);

        // Unknown option should not change anything or panic
        opts.set_option("UnknownOption", Some("foo"));
        assert_eq!(opts.hash_mb, 128);

        opts.set_option("move overhead", Some("100"));
        assert_eq!(opts.move_overhead_ms, 100);
    }
}

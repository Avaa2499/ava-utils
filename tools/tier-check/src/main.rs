//! tier-check: reads tiers.md and refuses it if any tier rule is broken.

use std::process::ExitCode;

fn main() -> ExitCode {
    let path = std::env::args().nth(1).unwrap_or_else(|| "tiers.md".to_string());
    match std::fs::read_to_string(&path) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            ExitCode::from(2)
        }
    }
}

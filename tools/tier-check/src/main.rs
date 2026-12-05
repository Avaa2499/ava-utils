//! tier-check: reads tiers.md and refuses it if any tier rule is broken.
//! Usage: tier-check [path/to/tiers.md]   (default: docs/tiers.md)

mod check;
mod parse;
#[cfg(test)]
mod tests;

use std::process::ExitCode;

fn main() -> ExitCode {
    let path = std::env::args().nth(1).unwrap_or_else(|| "docs/tiers.md".to_string());
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::from(2);
        }
    };
    let parsed = parse::parse(&text);
    let fails = check::check(&parsed);
    if !fails.is_empty() {
        for f in &fails {
            println!("FAIL: {f}");
        }
        println!("{} problem(s) in {path}", fails.len());
        return ExitCode::FAILURE;
    }
    if parsed.crates.is_empty() {
        println!("FAIL: no crates found in {path}");
        return ExitCode::FAILURE;
    }
    let top = parsed.crates.iter().map(|c| c.tier).max().unwrap_or(0);
    println!("OK: {} crates, tiers 0-{top}", parsed.crates.len());
    ExitCode::SUCCESS
}

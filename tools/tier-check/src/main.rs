//! tier-check: reads the crate list and refuses it if any tier rule is broken.
//! Usage: tier-check [path/to/crate-list.md] [--write path/to/crates.md]
//! (default: docs/crate-list.md). With `--write`, a list that passes is also written out as
//! crates.md.

mod check;
use tier_check::parse;
mod render;
#[cfg(test)]
mod tests;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (write, rest): (Vec<_>, Vec<_>) = args
        .iter()
        .enumerate()
        .partition(|(i, a)| *a == "--write" || (*i > 0 && args[i - 1] == "--write"));
    let write = write.get(1).map(|(_, a)| a.as_str());
    let path = rest
        .first()
        .map_or_else(|| "docs/crate-list.md".to_string(), |(_, a)| a.to_string());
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
    if let Some(out) = write {
        if let Err(e) = std::fs::write(out, render::crates_md(&parsed)) {
            eprintln!("error: cannot write {out}: {e}");
            return ExitCode::from(2);
        }
        println!("wrote {out}");
    }
    let top = parsed.crates.iter().map(|c| c.tier).max().unwrap_or(0);
    println!("OK: {} crates, tiers 0-{top}", parsed.crates.len());
    ExitCode::SUCCESS
}

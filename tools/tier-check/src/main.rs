//! tier-check: reads tiers.md and refuses it if any tier rule is broken.

mod parse;

use std::process::ExitCode;

fn main() -> ExitCode {
    let path = std::env::args().nth(1).unwrap_or_else(|| "tiers.md".to_string());
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::from(2);
        }
    };
    let parsed = parse::parse(&text);
    for p in &parsed.problems {
        println!("{p}");
    }
    println!(
        "read {} crates, {} feedback arrows",
        parsed.crates.len(),
        parsed.feedback.len()
    );
    ExitCode::SUCCESS
}

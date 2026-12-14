//! Build the same test library for player and the CLI integration test.

use std::fs;
use std::path::Path;
use std::process::Command;

pub fn build(library: &Path) {
    let source = library.with_extension("rs");
    fs::write(&source, include_str!("fake_mpv.rs")).unwrap();
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(rustc)
        .args([
            "--edition=2024",
            "--crate-type=cdylib",
            "--crate-name=fake_mpv",
            "-D",
            "warnings",
            "-o",
        ])
        .arg(library)
        .arg(source)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

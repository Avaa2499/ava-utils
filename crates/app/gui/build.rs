//! Compiles the Slint UI, and writes each crate's group (the folder it sits in under `crates/`).

use std::fmt::Write;
use std::path::Path;

fn main() {
    slint_build::compile("ui/app.slint").expect("compile ui/app.slint");

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let crates = Path::new(&manifest_dir).join("../..");
    let mut groups = Vec::new();
    for group in std::fs::read_dir(&crates).expect("read crates/").flatten() {
        let group_name = group.file_name().to_string_lossy().into_owned();
        if group_name == "app" || group_name == "lib" || !group.path().is_dir() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", group.path().display());
        for krate in std::fs::read_dir(group.path())
            .expect("read group")
            .flatten()
        {
            if krate.path().join("manifest.toml").is_file() {
                groups.push((
                    krate.file_name().to_string_lossy().into_owned(),
                    group_name.clone(),
                ));
            }
        }
    }
    groups.sort();
    let mut out = String::from("pub const GROUPS: &[(&str, &str)] = &[\n");
    for (name, group) in groups {
        writeln!(out, "    ({name:?}, {group:?}),").unwrap();
    }
    out.push_str("];\n");
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("groups.rs");
    std::fs::write(dest, out).expect("write groups.rs");
}

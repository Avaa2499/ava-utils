use std::env;
use std::fmt::Write;
use std::fs;
use std::io;
use std::path::Path;
use tier_check::parse::{Crate, parse};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [mode, src, template, out] if mode == "generate" || mode == "check" => {
            let crates = read_crates(Path::new(src))?;
            let template = fs::read_to_string(template)?;
            if !template.contains("/*DATA*/[]") {
                return Err("template has no /*DATA*/[] marker".into());
            }
            let html = template.replace("/*DATA*/[]", &data(&crates));
            if mode == "check" {
                if fs::read_to_string(out)? != html {
                    return Err("crate map is out of date. Run just crate-map".into());
                }
            } else {
                fs::write(out, html)?;
            }
            println!("{}", crates.len());
        }
        [mode, src, names @ ..] if mode == "show" => {
            let crates = read_crates(Path::new(src))?;
            for name in names {
                show(&crates, &name.to_string_lossy());
            }
        }
        _ => {
            return Err("usage: crate-map generate|check <list> <template> <output>\n       crate-map show <list> [name ...]".into());
        }
    }
    Ok(())
}

fn read_crates(path: &Path) -> io::Result<Vec<Crate>> {
    let parsed = parse(&fs::read_to_string(path)?);
    if !parsed.problems.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            parsed.problems.join("\n"),
        ));
    }
    Ok(parsed.crates)
}

fn show(crates: &[Crate], name: &str) {
    let Some(entry) = crates.iter().find(|entry| entry.name == name) else {
        println!("{name}: not in docs/crate-list.md");
        return;
    };
    let used_by = crates
        .iter()
        .filter(|other| other.uses.contains(&entry.name))
        .map(|other| other.name.as_str())
        .collect::<Vec<_>>();
    println!("{name} (tier {}): {}", entry.tier, entry.description);
    println!("  uses: {}", names_or_nothing(&entry.uses));
    println!("  used by: {}", names_or_nothing(&used_by));
}

fn names_or_nothing(names: &[impl std::borrow::Borrow<str>]) -> String {
    if names.is_empty() {
        "nothing".into()
    } else {
        names.join(", ")
    }
}

fn data(crates: &[Crate]) -> String {
    let entries = crates
        .iter()
        .map(|entry| {
            let uses = entry.uses.iter().map(|name| json(name)).collect::<Vec<_>>();
            format!(
                r#"{{"n":{},"t":{},"d":{},"u":[{}]}}"#,
                json(&entry.name),
                entry.tier,
                json(&entry.description),
                uses.join(",")
            )
        })
        .collect::<Vec<_>>();
    format!("[{}]", entries.join(","))
}

// Match the ASCII JSON used by the HTML template. Escape '<' to keep data
// inside the script element even if a description contains HTML.
fn json(value: &str) -> String {
    let mut out = String::from("\"");
    for unit in value.encode_utf16() {
        match unit {
            0x22 => out.push_str(r#"\""#),
            0x5c => out.push_str(r"\\"),
            8 => out.push_str(r"\b"),
            9 => out.push_str(r"\t"),
            10 => out.push_str(r"\n"),
            12 => out.push_str(r"\f"),
            13 => out.push_str(r"\r"),
            0x20..=0x7e if unit != u16::from(b'<') => out.push(char::from(unit as u8)),
            _ => write!(out, "\\u{unit:04x}").unwrap(),
        }
    }
    out.push('"');
    out
}

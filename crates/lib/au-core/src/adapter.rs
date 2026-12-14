//! The adapter that lets the program host any crate.

use serde_json::Value;

use crate::RealCtx;

/// A crate as the program sees it: its name, its manifest, how to turn command-line
/// arguments into its `Request`, and how to run one.
pub trait CrateAdapter: Sync {
    fn name(&self) -> &'static str;

    /// The text of the crate's `manifest.toml`.
    fn manifest(&self) -> &'static str;

    /// Turn command-line arguments (the command first) into the crate's `Request`, as JSON.
    /// A bad command or arguments return a message.
    fn parse_args(&self, args: &[String]) -> Result<Value, String>;

    /// Run one request (as JSON) and return the `Response` as JSON, or the error's message.
    fn run(&self, request: Value, ctx: &mut RealCtx) -> Result<Value, String>;

    /// True if `command` gives results over time (until the user stops it), not one reply.
    fn over_time(&self, _command: &str) -> bool {
        false
    }
}

/// True if the manifest says `listener = true`.
pub fn manifest_listener(manifest: &str) -> bool {
    manifest
        .parse::<toml::Table>()
        .ok()
        .and_then(|table| table.get("listener").and_then(toml::Value::as_bool))
        .unwrap_or(false)
}

/// True if the manifest marks this command as permanent.
pub fn command_is_permanent(manifest: &str, command: &str) -> bool {
    let Ok(table) = manifest.parse::<toml::Table>() else {
        return false;
    };
    let Some(toml::Value::Array(commands)) = table.get("commands") else {
        return false;
    };
    commands.iter().any(|entry| {
        entry.get("name").and_then(toml::Value::as_str) == Some(command)
            && entry.get("permanent").and_then(toml::Value::as_bool) == Some(true)
    })
}

/// The help lines of a manifest's commands: one command, or all if `command` is `None` or unknown.
pub fn command_help(manifest: &str, command: Option<&str>) -> String {
    let Ok(table) = manifest.parse::<toml::Table>() else {
        return "manifest could not be read".to_string();
    };
    let Some(toml::Value::Array(commands)) = table.get("commands") else {
        return "no commands".to_string();
    };
    let entries: Vec<(&str, &str)> = commands
        .iter()
        .filter_map(|c| {
            Some((
                c.get("name")?.as_str()?,
                c.get("help").and_then(toml::Value::as_str).unwrap_or(""),
            ))
        })
        .collect();
    let chosen: Vec<&(&str, &str)> = entries
        .iter()
        .filter(|(name, _)| Some(*name) == command)
        .collect();
    let shown: Vec<&(&str, &str)> = if chosen.is_empty() {
        entries.iter().collect()
    } else {
        chosen
    };
    shown
        .iter()
        .map(|(name, help)| format!("  {name}: {help}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "[[commands]]\nname = \"a\"\nhelp = \"do a\"\n[[commands]]\nname = \"b\"\nhelp = \"do b\"\n";

    #[test]
    fn help_for_one_or_all() {
        assert_eq!(command_help(MANIFEST, Some("b")), "  b: do b");
        assert_eq!(command_help(MANIFEST, None), "  a: do a\n  b: do b");
        assert_eq!(command_help(MANIFEST, Some("zzz")), "  a: do a\n  b: do b");
    }

    #[test]
    fn only_four_manifest_commands_are_permanent() {
        use std::{fs, path::Path};

        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut permanent = Vec::new();
        for group in fs::read_dir(crates).unwrap() {
            let group = group.unwrap();
            if !group.file_type().unwrap().is_dir() {
                continue;
            }
            for krate in fs::read_dir(group.path()).unwrap() {
                let path = krate.unwrap().path().join("manifest.toml");
                if !path.is_file() {
                    continue;
                }
                let manifest = fs::read_to_string(&path).unwrap();
                let table: toml::Table = manifest
                    .parse()
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                let name = table["name"].as_str().unwrap();
                for entry in table["commands"].as_array().unwrap() {
                    let command = entry["name"].as_str().unwrap();
                    let marked = entry.get("permanent").and_then(toml::Value::as_bool);
                    assert_eq!(
                        command_is_permanent(&manifest, command),
                        marked == Some(true),
                        "{name} {command}"
                    );
                    if marked == Some(true) {
                        permanent.push(format!("{name} {command}"));
                    }
                }
            }
        }
        permanent.sort();
        assert_eq!(
            permanent,
            [
                "contacts delete",
                "file-mover delete",
                "notes delete",
                "playback-log delete",
            ]
        );
    }
}

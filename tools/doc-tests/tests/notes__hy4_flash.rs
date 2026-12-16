use doc_tests::Home;
use std::path::{Path, PathBuf};

fn all_strings(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Array(items) => {
            for item in items {
                all_strings(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for (key, val) in map {
                out.push(key.clone());
                all_strings(val, out);
            }
        }
        _ => {}
    }
}

fn json_has(value: &serde_json::Value, needle: &str) -> bool {
    let mut strings = Vec::new();
    all_strings(value, &mut strings);
    strings.iter().any(|s| s.contains(needle))
}

fn md_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                md_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
                out.push(path);
            }
        }
    }
}

fn note_has(dir: &Path, needle: &str) -> bool {
    let mut files = Vec::new();
    md_files(dir, &mut files);
    files.iter().any(|path| {
        let name = path.to_string_lossy();
        let body = std::fs::read_to_string(path).unwrap_or_default();
        name.contains(needle) || body.contains(needle)
    })
}

fn find_note_file(dir: &Path, title: &str) -> Option<PathBuf> {
    let mut files = Vec::new();
    md_files(dir, &mut files);
    files.into_iter().find(|path| {
        let name = path.to_string_lossy();
        let body = std::fs::read_to_string(path).unwrap_or_default();
        name.contains(title) || body.contains(title)
    })
}

fn note_file_has(dir: &Path, title: &str, needle: &str) -> Option<bool> {
    find_note_file(dir, title)
        .map(|path| std::fs::read_to_string(path).unwrap_or_default().contains(needle))
}

// "Each note is a plain Markdown file in one folder, so any editor can open them without this crate." — crates/planning/notes/README.md
#[test]
fn create_writes_plain_markdown_file() {
    let home = Home::new();
    let r = home.run(&["notes", "create", "Shopping", "eggs, milk"]);
    assert!(r.ok(), "create failed: code={} stderr={}", r.code, r.stderr);
    assert!(note_has(home.path(), "Shopping"));
    assert!(note_has(home.path(), "eggs, milk"));
}

// "Notes whose title contains the text, ignoring case (empty finds all): find-by-title <text>" — crates/planning/notes/manifest.toml
#[test]
fn find_by_title_ignores_case() {
    let home = Home::new();
    assert!(home.run(&["notes", "create", "Shopping", "eggs"]).ok());
    assert!(home.run(&["notes", "create", "Recipes", "cake"]).ok());
    let r = home.run(&["notes", "find-by-title", "SHOP"]);
    assert!(r.ok(), "find failed: code={} stderr={}", r.code, r.stderr);
    let value = r.json();
    assert!(json_has(&value, "Shopping"));
    assert!(!json_has(&value, "Recipes"));
}

// "Notes whose title contains the text, ignoring case (empty finds all): find-by-title <text>" — crates/planning/notes/manifest.toml
#[test]
fn find_by_title_empty_finds_all() {
    let home = Home::new();
    assert!(home.run(&["notes", "create", "Alpha", "one"]).ok());
    assert!(home.run(&["notes", "create", "Beta", "two"]).ok());
    let r = home.run(&["notes", "find-by-title", ""]);
    assert!(r.ok(), "find failed: code={} stderr={}", r.code, r.stderr);
    let value = r.json();
    assert!(json_has(&value, "Alpha"));
    assert!(json_has(&value, "Beta"));
}

// "It finds notes by title only; searching inside them is document-index's job." — crates/planning/notes/README.md
#[test]
fn find_by_title_does_not_search_body() {
    let home = Home::new();
    assert!(home.run(&["notes", "create", "Shopping", "banana bread"]).ok());
    let body_hit = home.run(&["notes", "find-by-title", "banana"]);
    assert!(!json_has(&body_hit.json(), "Shopping"));
    let title_hit = home.run(&["notes", "find-by-title", "Shopping"]);
    assert!(json_has(&title_hit.json(), "Shopping"));
}

// "Change a note's body, title, or both: change <title> [--title <new title>] [--body <new body>]" — crates/planning/notes/manifest.toml
#[test]
fn change_body_only() {
    let home = Home::new();
    assert!(home.run(&["notes", "create", "Shopping", "eggs"]).ok());
    let r = home.run(&["notes", "change", "Shopping", "--body", "milk and bread"]);
    assert!(r.ok(), "change failed: code={} stderr={}", r.code, r.stderr);
    let found = home.run(&["notes", "find-by-title", "Shopping"]);
    let value = found.json();
    assert!(json_has(&value, "milk and bread"));
    assert!(!json_has(&value, "eggs"));
    assert_eq!(note_file_has(home.path(), "Shopping", "milk and bread"), Some(true));
    assert_eq!(note_file_has(home.path(), "Shopping", "eggs"), Some(false));
}

// "Change a note's body, title, or both: change <title> [--title <new title>] [--body <new body>]" — crates/planning/notes/manifest.toml
#[test]
fn change_title_only() {
    let home = Home::new();
    assert!(home.run(&["notes", "create", "Shopping", "eggs"]).ok());
    let r = home.run(&["notes", "change", "Shopping", "--title", "Groceries"]);
    assert!(r.ok(), "change failed: code={} stderr={}", r.code, r.stderr);
    let new_hit = home.run(&["notes", "find-by-title", "Groceries"]);
    let new_value = new_hit.json();
    assert!(json_has(&new_value, "Groceries"));
    assert!(json_has(&new_value, "eggs"));
    let old_hit = home.run(&["notes", "find-by-title", "Shopping"]);
    assert!(!json_has(&old_hit.json(), "Groceries"));
    assert!(note_has(home.path(), "Groceries"));
}

// "`delete` needs a yes in the terminal or GUI." — crates/planning/notes/README.md
#[test]
fn delete_requires_yes() {
    let home = Home::new();
    assert!(home.run(&["notes", "create", "Trash", "junk"]).ok());
    let without_yes = home.run(&["notes", "delete", "Trash"]);
    let after_no = home.run(&["notes", "find-by-title", "Trash"]);
    assert!(
        json_has(&after_no.json(), "Trash"),
        "note was deleted without a yes (code={})",
        without_yes.code
    );
    let with_yes = home.run_with_input(&["notes", "delete", "Trash"], "y\n");
    assert!(with_yes.ok(), "confirmed delete failed: code={} stderr={}", with_yes.code, with_yes.stderr);
    let after_yes = home.run(&["notes", "find-by-title", "Trash"]);
    assert!(!json_has(&after_yes.json(), "Trash"));
}

// "Delete one note by its exact title: delete <title>" — crates/planning/notes/manifest.toml
#[test]
fn delete_matches_exact_title_only() {
    let home = Home::new();
    assert!(home.run(&["notes", "create", "Shopping List", "items"]).ok());
    home.run_with_input(&["notes", "delete", "Shopping"], "y\n");
    let partial = home.run(&["notes", "find-by-title", "Shopping List"]);
    assert!(json_has(&partial.json(), "Shopping List"));
    let exact = home.run_with_input(&["notes", "delete", "Shopping List"], "y\n");
    assert!(exact.ok(), "delete failed: code={} stderr={}", exact.code, exact.stderr);
    let gone = home.run(&["notes", "find-by-title", "Shopping List"]);
    assert!(!json_has(&gone.json(), "Shopping List"));
}

// "Save a new note: create <title> <body>" — crates/planning/notes/manifest.toml
#[test]
fn create_and_find_unicode_and_odd_characters() {
    let home = Home::new();
    let title = "Café ⛺ 日本語";
    let body = "line one\n\"quoted\" & <tags> — 100%";
    let r = home.run(&["notes", "create", title, body]);
    assert!(r.ok(), "create failed: code={} stderr={}", r.code, r.stderr);
    let found = home.run(&["notes", "find-by-title", "日本語"]);
    let value = found.json();
    assert!(json_has(&value, "Café"));
    assert!(json_has(&value, "日本語"));
    assert!(note_has(home.path(), "Café"));
    assert!(note_has(home.path(), "日本語"));
    assert!(note_has(home.path(), "\"quoted\""));
}

// "Errors are sent back as messages and never crash the crate." — docs/architecture.md
#[test]
fn bad_command_reports_error_without_crashing() {
    let home = Home::new();
    let bad = home.run(&["notes", "bogus-command"]);
    assert!(!bad.ok(), "unknown command should be an error");
    assert!(!bad.stdout.is_empty() || !bad.stderr.is_empty());
    let still = home.run(&["notes", "find-by-title", ""]);
    assert!(still.ok(), "crate stopped answering after an error: {}", still.stderr);
}

// "The folder of Markdown notes, relative to the data folder unless absolute" — crates/planning/notes/manifest.toml
#[test]
fn absolute_folder_setting_is_honoured() {
    let home = Home::new();
    let home_abs = home.path().canonicalize().unwrap();
    let folder = home_abs.join("my-notes");
    std::fs::create_dir_all(&folder).unwrap();
    let config = format!("[notes]\nfolder = \"{}\"\n", folder.display());
    std::fs::write(home.path().join("config.toml"), config).unwrap();
    let r = home.run(&["notes", "create", "Configured", "in custom folder"]);
    assert!(r.ok(), "create failed: code={} stderr={}", r.code, r.stderr);
    assert!(note_has(&folder, "Configured"));
    assert!(note_has(&folder, "in custom folder"));
}

// "Save a new note: create <title> <body>" — crates/planning/notes/manifest.toml
#[test]
fn duplicate_title_does_not_break_the_crate() {
    let home = Home::new();
    let first = home.run(&["notes", "create", "Same", "first"]);
    assert!(first.ok(), "create failed: code={} stderr={}", first.code, first.stderr);
    home.run(&["notes", "create", "Same", "second"]);
    let found = home.run(&["notes", "find-by-title", "Same"]);
    assert!(found.ok(), "crate stopped answering after a duplicate: {}", found.stderr);
    assert!(json_has(&found.json(), "Same"));
}

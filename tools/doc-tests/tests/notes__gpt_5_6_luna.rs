use std::fs;
use std::path::{Path, PathBuf};

use doc_tests::Home;

fn markdown_files(root: &Path) -> Vec<PathBuf> {
    fn visit(path: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "md") {
                    out.push(path);
                }
            }
        }
    }

    let mut files = Vec::new();
    visit(root, &mut files);
    files
}

fn markdown_text(root: &Path) -> String {
    markdown_files(root)
        .into_iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

fn json_contains(value: &serde_json::Value, needle: &str) -> bool {
    match value {
        serde_json::Value::String(value) => value.contains(needle),
        serde_json::Value::Array(values) => values.iter().any(|value| json_contains(value, needle)),
        serde_json::Value::Object(values) => values.values().any(|value| json_contains(value, needle)),
        _ => false,
    }
}

// "Saves, changes and finds notes." — crates/planning/notes/README.md
// "The default path is `<install>/notes/notes/<title>.md`." — crates/planning/notes/README.md
// "`create <title> <body>` saves exactly the body, which can be empty." — crates/planning/notes/README.md
#[test]
fn create_saves_a_markdown_note() {
    let home = Home::new();
    let reply = home.run(&["notes", "create", "shopping", "eggs, milk"]);

    assert!(reply.ok(), "{}", reply.stderr);
    assert_eq!(
        reply.json()["Created"]["title"], "shopping",
        "the reply must name the saved note: {}",
        reply.stdout
    );

    let path = home.path().join("notes").join("notes").join("shopping.md");
    assert!(path.is_file(), "{} must exist", path.display());
    assert_eq!(fs::read_to_string(&path).unwrap(), "eggs, milk");
}

// "Each note is a plain Markdown file in one folder, so any editor can open them without this crate." — crates/planning/notes/README.md
#[test]
fn create_writes_a_plain_markdown_file() {
    let home = Home::new();
    let reply = home.run(&["notes", "create", "plain-note", "plain body"]);

    assert!(reply.ok(), "{}", reply.stderr);

    let notes = home.path().join("notes");
    let files = markdown_files(&notes);
    assert!(!files.is_empty());
    assert!(files.iter().any(|path| {
        fs::read_to_string(path)
            .map(|text| text.contains("plain body"))
            .unwrap_or(false)
    }));
}

// "Notes whose title contains the text, ignoring case (empty finds all): find-by-title <text>" — crates/planning/notes/manifest.toml
#[test]
fn find_by_title_is_case_insensitive() {
    let home = Home::new();
    assert!(home
        .run(&["notes", "create", "ShoppingList", "eggs"])
        .ok());

    let reply = home.run(&["notes", "find-by-title", "shopping"]);
    assert!(reply.ok(), "{}", reply.stderr);
    assert!(
        reply.stdout.to_lowercase().contains("shopping")
            || json_contains(&reply.json(), "ShoppingList")
    );
}

// "Notes whose title contains the text, ignoring case (empty finds all): find-by-title <text>" — crates/planning/notes/manifest.toml
#[test]
fn empty_find_returns_two_notes() {
    let home = Home::new();
    assert!(home.run(&["notes", "create", "first", "one"]).ok());
    assert!(home.run(&["notes", "create", "second", "two"]).ok());

    let reply = home.run(&["notes", "find-by-title", ""]);
    assert!(reply.ok(), "{}", reply.stderr);
    assert!(
        (reply.stdout.contains("first") && reply.stdout.contains("second"))
            || (json_contains(&reply.json(), "first") && json_contains(&reply.json(), "second"))
    );
}

// "The filename keeps the title's case and Unicode. Use 1 to 252 bytes. The title cannot start with a dot or contain a slash or NUL." — crates/planning/notes/README.md
// "Notes whose title contains the text, ignoring case (empty finds all): find-by-title <text>" — crates/planning/notes/manifest.toml
#[test]
fn unicode_and_odd_characters_are_accepted_as_titles_and_bodies() {
    let home = Home::new();
    let title = "café β? !";
    let body = "naïve — 日本語\nline two";

    let reply = home.run(&["notes", "create", title, body]);
    assert!(reply.ok(), "{}", reply.stderr);

    let path = home.path().join("notes").join("notes").join(format!("{title}.md"));
    assert!(path.is_file(), "{} must exist", path.display());
    assert_eq!(fs::read_to_string(&path).unwrap(), body);

    let found = home.run(&["notes", "find-by-title", "CAFÉ"]);
    assert!(found.ok(), "{}", found.stderr);
    let reply = found.json();
    let notes = reply["Found"]["notes"]
        .as_array()
        .unwrap_or_else(|| panic!("no note list in {}", found.stdout));
    assert!(
        notes
            .iter()
            .any(|note| note["title"] == title && note["body"] == body),
        "the search must return the note with its title and body: {}",
        found.stdout
    );
}

// "The title cannot start with a dot or contain a slash or NUL." — crates/planning/notes/README.md
#[test]
fn title_with_a_slash_is_rejected() {
    let home = Home::new();
    let notes = home.path().join("notes");

    let reply = home.run(&["notes", "create", "café/β? !", "never saved"]);

    assert_eq!(reply.code, 1, "{}", reply.stderr);
    assert!(
        reply.stderr.contains("invalid note title") && reply.stderr.contains("café/β? !"),
        "the error must name the rejected title: {}",
        reply.stderr
    );
    assert!(reply.stdout.is_empty(), "{}", reply.stdout);
    assert!(markdown_files(&notes).is_empty(), "no note may be saved");
}

// "Change a note's body, title, or both: change <title> [--title <new title>] [--body <new body>]" — crates/planning/notes/manifest.toml
// "A rename publishes the new file before it removes the old one." — crates/planning/notes/README.md
#[test]
fn change_updates_body_and_title() {
    let home = Home::new();
    assert!(home
        .run(&["notes", "create", "old-title", "old body"])
        .ok());

    let reply = home.run(&[
        "notes",
        "change",
        "old-title",
        "--title",
        "new-title",
        "--body",
        "new body",
    ]);
    assert!(reply.ok(), "{}", reply.stderr);
    assert_eq!(
        reply.json()["Renamed"]["title"], "new-title",
        "the reply must name the new title: {}",
        reply.stdout
    );

    let notes = home.path().join("notes").join("notes");
    assert!(
        !notes.join("old-title.md").exists(),
        "the note must not stay under its old title"
    );
    assert_eq!(
        fs::read_to_string(notes.join("new-title.md")).unwrap(),
        "new body",
        "the renamed note must hold the new body"
    );
}

// "Delete needs approval in the terminal or GUI." — crates/planning/notes/README.md
#[test]
fn delete_requires_confirmation() {
    let home = Home::new();
    assert!(home
        .run(&["notes", "create", "keep-me", "body"])
        .ok());

    let reply = home.run_with_input(&["notes", "delete", "keep-me"], "n\n");
    assert!(!reply.ok());

    let path = home.path().join("notes").join("notes").join("keep-me.md");
    assert!(path.is_file(), "{} must still exist", path.display());
    assert_eq!(fs::read_to_string(&path).unwrap(), "body");
}

// "`delete <title>` ... Delete needs approval in the terminal or GUI." — crates/planning/notes/README.md
#[test]
fn confirmed_delete_removes_the_note() {
    let home = Home::new();
    assert!(home
        .run(&["notes", "create", "remove-me", "temporary"])
        .ok());

    let reply = home.run_with_input(&["notes", "delete", "remove-me"], "y\n");
    assert!(reply.ok(), "{}", reply.stderr);

    let text = markdown_text(&home.path().join("notes"));
    assert!(!text.contains("temporary"));
    let find = home.run(&["notes", "find-by-title", "remove-me"]);
    assert!(find.ok(), "{}", find.stderr);
    assert!(!find.stdout.contains("remove-me") || !json_contains(&find.json(), "remove-me"));
}

// "Delete one note by its exact title: delete <title>" — crates/planning/notes/manifest.toml
#[test]
fn delete_does_not_match_a_partial_title() {
    let home = Home::new();
    assert!(home
        .run(&["notes", "create", "full title", "body"])
        .ok());

    let reply = home.run_with_input(&["notes", "delete", "full"], "y\n");
    assert!(!reply.ok());

    let text = markdown_text(&home.path().join("notes"));
    assert!(text.contains("body"));
}

// "Save a new note: create <title> <body>" — crates/planning/notes/manifest.toml
// "`create <title> <body>` saves exactly the body, which can be empty. An existing title is an error." — crates/planning/notes/README.md
#[test]
fn duplicate_creation_returns_a_reply_without_corrupting_existing_note() {
    let home = Home::new();
    assert!(home
        .run(&["notes", "create", "duplicate", "original"])
        .ok());

    let second = home.run(&["notes", "create", "duplicate", "replacement"]);

    assert_eq!(second.code, 1, "{}", second.stderr);
    assert!(
        second.stderr.contains("already exists") && second.stderr.contains("duplicate"),
        "the duplicate must be reported as an error naming the note: {}",
        second.stderr
    );
    assert!(second.stdout.is_empty(), "{}", second.stdout);

    let notes = home.path().join("notes").join("notes");
    assert_eq!(
        fs::read_to_string(notes.join("duplicate.md")).unwrap(),
        "original",
        "the existing note must keep its original body"
    );
    let files = markdown_files(&notes);
    assert_eq!(files.len(), 1, "no second note may be saved: {files:?}");
}

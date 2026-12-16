use doc_tests::Home;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => out.push(s.clone()),
        Value::Array(items) => {
            for item in items {
                collect_strings(item, out);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                out.push(key.clone());
                collect_strings(item, out);
            }
        }
        _ => {}
    }
}

fn stdout_strings(stdout: &str) -> Vec<String> {
    let mut out = vec![stdout.to_owned()];
    if let Ok(value) = serde_json::from_str::<Value>(stdout) {
        collect_strings(&value, &mut out);
    }
    out
}

fn any_string_contains_ci(stdout: &str, needle: &str) -> bool {
    let needle_lower = needle.to_lowercase();
    stdout_strings(stdout)
        .iter()
        .any(|s| s.to_lowercase().contains(&needle_lower))
}

fn any_string_equals(stdout: &str, needle: &str) -> bool {
    stdout_strings(stdout).iter().any(|s| s == needle)
}

fn text_contains_ci(haystack: &str, needle: &str) -> bool {
    haystack
        .to_lowercase()
        .contains(&needle.to_lowercase())
}

fn is_markdown_file(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let name = name.to_string_lossy();
    if name.contains(".tmp-") {
        return false;
    }
    name == ".md"
        || path.extension().is_some_and(|ext| {
            let ext = ext.to_string_lossy();
            ext == "md" || ext == "markdown"
        })
}

fn markdown_files(root: &Path) -> Vec<PathBuf> {
    let mut stack = vec![root.to_path_buf()];
    let mut out = Vec::new();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if is_markdown_file(&path) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn markdown_contents(root: &Path) -> Vec<(PathBuf, String)> {
    markdown_files(root)
        .into_iter()
        .filter_map(|path| {
            std::fs::read(&path)
                .ok()
                .map(|bytes| (path.clone(), String::from_utf8_lossy(&bytes).into_owned()))
        })
        .collect()
}

fn any_markdown_contains(root: &Path, needle: &str) -> bool {
    markdown_contents(root)
        .iter()
        .any(|(_, contents)| contents.contains(needle))
}

fn markdown_count_containing(root: &Path, needle: &str) -> usize {
    markdown_contents(root)
        .iter()
        .filter(|(_, contents)| contents.contains(needle))
        .count()
}

// "Each note is a plain Markdown file in one folder, so any editor can open them without this crate." -- crates/planning/notes/README.md
// "Save a new note: create <title> <body>" -- crates/planning/notes/manifest.toml
// "All other commands run at once." -- docs/rules.md
#[test]
fn create_saves_plain_markdown_file_in_one_folder() {
    let home = Home::new();
    let reply = home.run(&[
        "notes",
        "create",
        "Shopping List Alpha",
        "eggs-milk-body-marker-42",
    ]);
    assert!(
        reply.ok(),
        "create failed: code={} stdout={} stderr={}",
        reply.code,
        reply.stdout,
        reply.stderr
    );

    let find = home.run(&["notes", "find-by-title", "Shopping"]);
    assert!(
        find.ok(),
        "find after create failed: code={} stdout={} stderr={}",
        find.code,
        find.stdout,
        find.stderr
    );
    assert!(
        any_string_contains_ci(&find.stdout, "shopping"),
        "created note title not found in reply: {}",
        find.stdout
    );

    let files = markdown_contents(home.path());
    assert!(
        !files.is_empty(),
        "no Markdown note file found under {:?}",
        home.path()
    );
    assert!(
        files
            .iter()
            .any(|(_, contents)| contents.contains("eggs-milk-body-marker-42")),
        "note body is not readable as plain text in a Markdown file: {:?}",
        files
    );
    let parents: BTreeSet<PathBuf> = files
        .iter()
        .filter_map(|(path, _)| path.parent().map(|parent| parent.to_path_buf()))
        .collect();
    assert_eq!(
        parents.len(),
        1,
        "all notes must be in one folder, found: {:?}",
        parents
    );
    assert!(
        files.iter().any(|(path, contents)| {
            text_contains_ci(&format!("{} {}", path.display(), contents), "shopping")
        }),
        "neither filename nor contents identify the note title: {:?}",
        files
    );
}

// "Notes whose title contains the text, ignoring case (empty finds all): find-by-title <text>" -- crates/planning/notes/manifest.toml
#[test]
fn find_by_title_is_case_insensitive_substring() {
    let home = Home::new();
    let create = home.run(&[
        "notes",
        "create",
        "Quarterly Planning",
        "budget-body-marker-one",
    ]);
    assert!(
        create.ok(),
        "create failed: code={} stdout={} stderr={}",
        create.code,
        create.stdout,
        create.stderr
    );

    for needle in ["planning", "QUARTER", "uarterly Plan"] {
        let find = home.run(&["notes", "find-by-title", needle]);
        assert!(
            find.ok(),
            "find-by-title {:?} failed: code={} stdout={} stderr={}",
            needle,
            find.code,
            find.stdout,
            find.stderr
        );
        assert!(
            any_string_contains_ci(&find.stdout, "Quarterly Planning"),
            "find-by-title {:?} did not return the note: {}",
            needle,
            find.stdout
        );
    }

    let no_match = home.run(&["notes", "find-by-title", "QuarterlyXYZNope"]);
    assert!(
        no_match.ok(),
        "find with no match failed: code={} stdout={} stderr={}",
        no_match.code,
        no_match.stdout,
        no_match.stderr
    );
    assert!(
        !any_string_contains_ci(&no_match.stdout, "Quarterly Planning"),
        "find unexpectedly returned a non-matching note: {}",
        no_match.stdout
    );
}

// "Notes whose title contains the text, ignoring case (empty finds all): find-by-title <text>" -- crates/planning/notes/manifest.toml
#[test]
fn find_by_title_empty_finds_all() {
    let home = Home::new();
    for (title, body) in [
        ("AlphaTitleOne", "alpha-body-marker-a1"),
        ("BetaTitleTwo", "beta-body-marker-b2"),
    ] {
        let create = home.run(&["notes", "create", title, body]);
        assert!(
            create.ok(),
            "create {:?} failed: code={} stdout={} stderr={}",
            title,
            create.code,
            create.stdout,
            create.stderr
        );
    }

    let find = home.run(&["notes", "find-by-title", ""]);
    assert!(
        find.ok(),
        "find-by-title with empty text failed: code={} stdout={} stderr={}",
        find.code,
        find.stdout,
        find.stderr
    );
    assert!(
        any_string_contains_ci(&find.stdout, "AlphaTitleOne"),
        "empty find did not return first note: {}",
        find.stdout
    );
    assert!(
        any_string_contains_ci(&find.stdout, "BetaTitleTwo"),
        "empty find did not return second note: {}",
        find.stdout
    );
    assert!(any_markdown_contains(home.path(), "alpha-body-marker-a1"));
    assert!(any_markdown_contains(home.path(), "beta-body-marker-b2"));

    let parents: BTreeSet<PathBuf> = markdown_files(home.path())
        .iter()
        .filter_map(|path| path.parent().map(|parent| parent.to_path_buf()))
        .collect();
    assert_eq!(
        parents.len(),
        1,
        "two notes must live in one folder, found: {:?}",
        parents
    );
}

// "It finds notes by title only; searching inside them is document-index's job." -- crates/planning/notes/README.md
#[test]
fn find_by_title_searches_titles_only_not_bodies() {
    let home = Home::new();
    let first = home.run(&[
        "notes",
        "create",
        "Weekly Report",
        "quixotic-body-token-123",
    ]);
    assert!(first.ok(), "first create failed: {}", first.stdout);
    let second = home.run(&[
        "notes",
        "create",
        "Shopping List",
        "Weekly Report mentioned only in this body 999",
    ]);
    assert!(second.ok(), "second create failed: {}", second.stdout);

    let by_body = home.run(&["notes", "find-by-title", "quixotic-body-token-123"]);
    assert!(
        by_body.ok(),
        "body-only find failed: code={} stdout={} stderr={}",
        by_body.code,
        by_body.stdout,
        by_body.stderr
    );
    assert!(
        !any_string_contains_ci(&by_body.stdout, "Weekly Report"),
        "body-only text matched a note by title search: {}",
        by_body.stdout
    );
    assert!(
        !any_string_contains_ci(&by_body.stdout, "Shopping List"),
        "body-only text matched a note by title search: {}",
        by_body.stdout
    );

    let by_title = home.run(&["notes", "find-by-title", "weekly"]);
    assert!(
        by_title.ok(),
        "title find failed: code={} stdout={} stderr={}",
        by_title.code,
        by_title.stdout,
        by_title.stderr
    );
    assert!(
        any_string_contains_ci(&by_title.stdout, "Weekly Report"),
        "title find did not return matching title: {}",
        by_title.stdout
    );
    assert!(
        !any_string_contains_ci(&by_title.stdout, "Shopping List"),
        "title find returned a note whose body mentions the term: {}",
        by_title.stdout
    );
}

// "Change a note's body, title, or both: change <title> [--title <new title>] [--body <new body>]" -- crates/planning/notes/manifest.toml
#[test]
fn change_body_only_replaces_body() {
    let home = Home::new();
    let create = home.run(&[
        "notes",
        "create",
        "BodyChangeTarget",
        "old-body-marker-111",
    ]);
    assert!(
        create.ok(),
        "create failed: code={} stdout={} stderr={}",
        create.code,
        create.stdout,
        create.stderr
    );
    assert!(any_markdown_contains(
        home.path(),
        "old-body-marker-111"
    ));

    let change = home.run(&[
        "notes",
        "change",
        "BodyChangeTarget",
        "--body",
        "new-body-marker-222",
    ]);
    assert!(
        change.ok(),
        "change --body failed: code={} stdout={} stderr={}",
        change.code,
        change.stdout,
        change.stderr
    );
    assert!(any_markdown_contains(
        home.path(),
        "new-body-marker-222"
    ));
    assert!(
        !any_markdown_contains(home.path(), "old-body-marker-111"),
        "old body still present on disk after change"
    );

    let find = home.run(&["notes", "find-by-title", "BodyChangeTarget"]);
    assert!(find.ok(), "find after body change failed: {}", find.stdout);
    assert!(
        any_string_contains_ci(&find.stdout, "BodyChangeTarget"),
        "note not findable by its unchanged title after body change: {}",
        find.stdout
    );
}

// "Change a note's body, title, or both: change <title> [--title <new title>] [--body <new body>]" -- crates/planning/notes/manifest.toml
#[test]
fn change_title_and_body_renames_note() {
    let home = Home::new();
    let create = home.run(&["notes", "create", "OldTitleZZZ", "old-body-marker-333"]);
    assert!(
        create.ok(),
        "create failed: code={} stdout={} stderr={}",
        create.code,
        create.stdout,
        create.stderr
    );

    let change = home.run(&[
        "notes",
        "change",
        "OldTitleZZZ",
        "--title",
        "NewTitleYYY",
        "--body",
        "changed-body-marker-444",
    ]);
    assert!(
        change.ok(),
        "change --title/--body failed: code={} stdout={} stderr={}",
        change.code,
        change.stdout,
        change.stderr
    );

    let find_new = home.run(&["notes", "find-by-title", "NewTitleYYY"]);
    assert!(
        find_new.ok(),
        "find by new title failed: code={} stdout={} stderr={}",
        find_new.code,
        find_new.stdout,
        find_new.stderr
    );
    assert!(
        any_string_contains_ci(&find_new.stdout, "NewTitleYYY"),
        "new title not found after rename: {}",
        find_new.stdout
    );

    let find_old = home.run(&["notes", "find-by-title", "OldTitleZZZ"]);
    assert!(
        find_old.ok(),
        "find by old title failed: code={} stdout={} stderr={}",
        find_old.code,
        find_old.stdout,
        find_old.stderr
    );
    assert!(
        !any_string_equals(&find_old.stdout, "OldTitleZZZ"),
        "old title still returned after rename: {}",
        find_old.stdout
    );
    assert!(
        !text_contains_ci(&find_old.stdout, "OldTitleZZZ"),
        "old title still appears after rename: {}",
        find_old.stdout
    );
    assert!(any_markdown_contains(
        home.path(),
        "changed-body-marker-444"
    ));
    assert!(
        !any_markdown_contains(home.path(), "old-body-marker-333"),
        "old body still present on disk after change"
    );
}

// "`delete` needs a yes in the terminal or GUI." -- crates/planning/notes/README.md
// "Delete one note by its exact title: delete <title>" -- crates/planning/notes/manifest.toml
// "The visitor sends these jobs only after a yes." -- docs/rules.md
#[test]
fn delete_needs_yes_and_uses_exact_title() {
    let home = Home::new();
    let first = home.run(&[
        "notes",
        "create",
        "ExactTarget",
        "exact-target-body-555",
    ]);
    assert!(first.ok(), "first create failed: {}", first.stdout);
    let second = home.run(&[
        "notes",
        "create",
        "ExactTargetPlus",
        "exact-plus-body-666",
    ]);
    assert!(second.ok(), "second create failed: {}", second.stdout);

    let _declined = home.run_with_input(&["notes", "delete", "ExactTarget"], "n\n");
    let after_decline = home.run(&["notes", "find-by-title", "ExactTarget"]);
    assert!(
        after_decline.ok(),
        "find after declined delete failed: {}",
        after_decline.stdout
    );
    assert!(
        any_string_equals(&after_decline.stdout, "ExactTarget"),
        "declining the prompt still deleted the note: {}",
        after_decline.stdout
    );

    let deleted = home.run_with_input(&["notes", "delete", "ExactTarget"], "y\n");
    assert!(
        deleted.ok(),
        "delete after yes failed: code={} stdout={} stderr={}",
        deleted.code,
        deleted.stdout,
        deleted.stderr
    );

    let after = home.run(&["notes", "find-by-title", "ExactTarget"]);
    assert!(
        after.ok(),
        "find after delete failed: code={} stdout={} stderr={}",
        after.code,
        after.stdout,
        after.stderr
    );
    assert!(
        any_string_equals(&after.stdout, "ExactTargetPlus"),
        "similarly titled note was wrongly deleted: {}",
        after.stdout
    );
    assert!(
        !any_string_equals(&after.stdout, "ExactTarget"),
        "exactly titled note still present after delete: {}",
        after.stdout
    );
    assert!(any_markdown_contains(home.path(), "exact-plus-body-666"));
    assert!(
        !any_markdown_contains(home.path(), "exact-target-body-555"),
        "deleted note body still present on disk"
    );
}

// "Errors are sent back as messages and never crash the crate." -- docs/architecture.md
#[test]
fn missing_notes_error_but_crate_survives() {
    let home = Home::new();
    let create = home.run(&[
        "notes",
        "create",
        "SurvivorNote",
        "survivor-body-777",
    ]);
    assert!(
        create.ok(),
        "create failed: code={} stdout={} stderr={}",
        create.code,
        create.stdout,
        create.stderr
    );

    let change_missing = home.run(&[
        "notes",
        "change",
        "NoSuchNoteZZZ",
        "--body",
        "replacement-body-marker",
    ]);
    assert!(
        !change_missing.ok(),
        "changing a missing note unexpectedly succeeded: code={} stdout={} stderr={}",
        change_missing.code,
        change_missing.stdout,
        change_missing.stderr
    );

    let delete_missing =
        home.run_with_input(&["notes", "delete", "NoSuchNoteZZZ"], "y\n");
    assert!(
        !delete_missing.ok(),
        "deleting a missing note unexpectedly succeeded: code={} stdout={} stderr={}",
        delete_missing.code,
        delete_missing.stdout,
        delete_missing.stderr
    );

    let find_missing = home.run(&["notes", "find-by-title", "NoSuchNoteZZZ"]);
    assert!(
        find_missing.ok(),
        "find with no matches failed: code={} stdout={} stderr={}",
        find_missing.code,
        find_missing.stdout,
        find_missing.stderr
    );
    assert!(
        !any_string_equals(&find_missing.stdout, "NoSuchNoteZZZ"),
        "find returned a missing note: {}",
        find_missing.stdout
    );

    let after = home.run(&[
        "notes",
        "create",
        "AfterErrorsNote",
        "after-errors-body-marker",
    ]);
    assert!(
        after.ok(),
        "crate did not survive earlier errors: code={} stdout={} stderr={}",
        after.code,
        after.stdout,
        after.stderr
    );
    let find_survivor = home.run(&["notes", "find-by-title", "SurvivorNote"]);
    assert!(find_survivor.ok());
    assert!(
        any_string_contains_ci(&find_survivor.stdout, "SurvivorNote"),
        "original note lost after errors: {}",
        find_survivor.stdout
    );
    assert!(any_markdown_contains(home.path(), "survivor-body-777"));
    assert!(any_markdown_contains(
        home.path(),
        "after-errors-body-marker"
    ));
}

// "Save a new note: create <title> <body>" -- crates/planning/notes/manifest.toml
#[test]
fn unicode_and_odd_characters_round_trip() {
    let home = Home::new();
    let title = "Café ☕ Déjà Vu!";
    let body = "Ünïcodé body — 日本語テスト ✓";
    let create = home.run(&["notes", "create", title, body]);
    assert!(
        create.ok(),
        "create with unicode/odd title failed: code={} stdout={} stderr={}",
        create.code,
        create.stdout,
        create.stderr
    );

    let find = home.run(&["notes", "find-by-title", "café"]);
    assert!(
        find.ok(),
        "unicode find failed: code={} stdout={} stderr={}",
        find.code,
        find.stdout,
        find.stderr
    );
    assert!(
        any_string_contains_ci(&find.stdout, "caf"),
        "unicode-titled note not found by lowercase prefix: {}",
        find.stdout
    );

    let find_upper = home.run(&["notes", "find-by-title", "CAF"]);
    assert!(find_upper.ok());
    assert!(
        any_string_contains_ci(&find_upper.stdout, "caf"),
        "unicode-titled note not found by uppercase prefix: {}",
        find_upper.stdout
    );

    assert!(
        any_markdown_contains(home.path(), "日本語テスト"),
        "unicode body was not preserved in the plain Markdown file"
    );
    assert!(any_markdown_contains(home.path(), "Ünïcodé"));
}

// "Errors are sent back as messages and never crash the crate." -- docs/architecture.md
// "Save a new note: create <title> <body>" -- crates/planning/notes/manifest.toml
#[test]
fn duplicate_title_is_consistent_and_crate_survives() {
    let home = Home::new();
    let first = home.run(&[
        "notes",
        "create",
        "DuplicateTitle",
        "first-unique-body-aaa",
    ]);
    assert!(
        first.ok(),
        "first create failed: code={} stdout={} stderr={}",
        first.code,
        first.stdout,
        first.stderr
    );

    let second = home.run(&[
        "notes",
        "create",
        "DuplicateTitle",
        "second-unique-body-bbb",
    ]);

    let find_after = home.run(&["notes", "find-by-title", "DuplicateTitle"]);
    assert!(
        find_after.ok(),
        "crate did not survive duplicate create: code={} stdout={} stderr={}",
        find_after.code,
        find_after.stdout,
        find_after.stderr
    );
    assert!(
        any_string_equals(&find_after.stdout, "DuplicateTitle"),
        "note not findable after duplicate create attempt: {}",
        find_after.stdout
    );

    if second.ok() {
        assert!(
            any_markdown_contains(home.path(), "second-unique-body-bbb"),
            "second create reported success but its body is not on disk"
        );
    } else {
        assert!(
            any_markdown_contains(home.path(), "first-unique-body-aaa"),
            "rejected duplicate lost the original note body"
        );
        assert!(
            !any_markdown_contains(home.path(), "second-unique-body-bbb"),
            "rejected duplicate body was stored"
        );
        assert_eq!(
            markdown_count_containing(home.path(), "first-unique-body-aaa"),
            1,
            "original note should exist exactly once after rejected duplicate"
        );
    }

    let third = home.run(&[
        "notes",
        "create",
        "DistinctAfterDuplicate",
        "distinct-after-duplicate-body",
    ]);
    assert!(
        third.ok(),
        "crate did not survive duplicate attempt: code={} stdout={} stderr={}",
        third.code,
        third.stdout,
        third.stderr
    );
}

// "Errors are sent back as messages and never crash the crate." -- docs/architecture.md
// "Save a new note: create <title> <body>" -- crates/planning/notes/manifest.toml
#[test]
fn empty_and_missing_arguments_are_graceful() {
    let home = Home::new();

    let empty_body = home.run(&["notes", "create", "EmptyBodyTitle", ""]);
    if empty_body.ok() {
        let find = home.run(&["notes", "find-by-title", "EmptyBodyTitle"]);
        assert!(find.ok(), "find of empty-body note failed: {}", find.stdout);
        assert!(
            any_string_contains_ci(&find.stdout, "EmptyBodyTitle"),
            "accepted empty-body note is not findable: {}",
            find.stdout
        );
    } else {
        let find = home.run(&["notes", "find-by-title", "EmptyBodyTitle"]);
        assert!(find.ok(), "find after rejected empty body failed: {}", find.stdout);
        assert!(
            !any_string_equals(&find.stdout, "EmptyBodyTitle"),
            "rejected empty-body note is nevertheless present: {}",
            find.stdout
        );
    }

    let empty_title = home.run(&["notes", "create", "", "orphan-empty-title-body-ccc"]);
    if empty_title.ok() {
        assert!(
            any_markdown_contains(home.path(), "orphan-empty-title-body-ccc"),
            "accepted empty-title note body is not on disk"
        );
    } else {
        assert!(
            !any_markdown_contains(home.path(), "orphan-empty-title-body-ccc"),
            "rejected empty-title note body was stored"
        );
    }

    let missing_body_arg = home.run(&["notes", "create", "MissingBodyArgTitle"]);
    if missing_body_arg.ok() {
        let find = home.run(&["notes", "find-by-title", "MissingBodyArgTitle"]);
        assert!(find.ok(), "find after missing-body-arg create failed: {}", find.stdout);
        assert!(
            any_string_contains_ci(&find.stdout, "MissingBodyArgTitle"),
            "accepted missing-body-arg note is not findable: {}",
            find.stdout
        );
    }

    let normal = home.run(&[
        "notes",
        "create",
        "AfterEmptyAttempts",
        "after-empty-body-marker",
    ]);
    assert!(
        normal.ok(),
        "crate did not survive empty/missing attempts: code={} stdout={} stderr={}",
        normal.code,
        normal.stdout,
        normal.stderr
    );
    let find_normal = home.run(&["notes", "find-by-title", "AfterEmptyAttempts"]);
    assert!(find_normal.ok());
    assert!(
        any_string_contains_ci(&find_normal.stdout, "AfterEmptyAttempts"),
        "normal note after empty/missing attempts not findable: {}",
        find_normal.stdout
    );
}

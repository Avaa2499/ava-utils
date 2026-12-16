use doc_tests::Home;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn ics_path(home: &Path) -> PathBuf {
    home.join("todo-list").join("todo.ics")
}

fn read_ics(home: &Path) -> String {
    fs::read_to_string(ics_path(home)).expect("todo-list should have written todo.ics")
}

fn uid_values(ics: &str) -> Vec<String> {
    let mut uids = Vec::new();
    for raw in ics.lines() {
        let line = raw.trim();
        let Some(colon) = line.find(':') else {
            continue;
        };
        let name = line[..colon]
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        if name == "UID" {
            uids.push(line[colon + 1..].trim().to_string());
        }
    }
    uids
}

fn only_uid(home: &Path) -> String {
    let uids = uid_values(&read_ics(home));
    assert_eq!(uids.len(), 1, "expected exactly one task, found {uids:?}");
    uids[0].clone()
}

fn json_has(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(s) => s.contains(needle),
        Value::Array(items) => items.iter().any(|item| json_has(item, needle)),
        Value::Object(map) => map.values().any(|item| json_has(item, needle)),
        _ => false,
    }
}

fn stdout_mentions(stdout: &str, needle: &str) -> bool {
    match serde_json::from_str::<Value>(stdout) {
        Ok(value) => json_has(&value, needle),
        Err(_) => stdout.contains(needle),
    }
}

#[test]
fn add_without_due_stores_task_as_not_done() {
    // "Add a task, not done: add <title> [<due-ms>]. Times are Unix milliseconds."
    // crates/planning/todo-list/manifest.toml
    let home = Home::new();
    let add = home.run(&["todo-list", "add", "Buy milk"]);
    assert!(add.ok(), "add failed: {}{}", add.stdout, add.stderr);

    let ics = read_ics(home.path());
    assert!(ics.contains("VTODO"), "stored file should hold an iCalendar to-do: {ics}");
    assert!(ics.contains("Buy milk"), "stored file should hold the title: {ics}");
    assert!(!ics.contains("COMPLETED"), "a new task must not be done: {ics}");
    assert!(!ics.contains("DUE"), "a task added without a due date must not carry one: {ics}");

    let all = home.run(&["todo-list", "all"]);
    assert!(all.ok());
    assert!(stdout_mentions(&all.stdout, "Buy milk"), "all should list the task: {}", all.stdout);
}

#[test]
fn due_returns_undone_tasks_at_or_before_the_moment_only() {
    // "Tasks not done, due at or before a moment: due <by-ms>. Times are Unix milliseconds."
    // crates/planning/todo-list/manifest.toml
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "early-one", "1000"]).ok());
    assert!(home.run(&["todo-list", "add", "early-two", "2000"]).ok());
    assert!(home.run(&["todo-list", "add", "late-one", "3000"]).ok());
    assert!(home.run(&["todo-list", "add", "undated-one"]).ok());

    let due = home.run(&["todo-list", "due", "2000"]);
    assert!(due.ok(), "due failed: {}{}", due.stdout, due.stderr);
    assert!(stdout_mentions(&due.stdout, "early-one"), "{}", due.stdout);
    assert!(
        stdout_mentions(&due.stdout, "early-two"),
        "'at or before' must include a task due exactly at the moment: {}",
        due.stdout
    );
    assert!(!stdout_mentions(&due.stdout, "late-one"), "{}", due.stdout);
    assert!(!stdout_mentions(&due.stdout, "undated-one"), "{}", due.stdout);
}

#[test]
fn all_sorts_by_due_date_with_undated_last() {
    // "Every task, sorted by due date, with undated tasks last"
    // crates/planning/todo-list/manifest.toml
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "ZZZ-last-dated", "2000"]).ok());
    assert!(home.run(&["todo-list", "add", "AAA-first-dated", "1000"]).ok());
    assert!(home.run(&["todo-list", "add", "MMM-middle-dated", "1500"]).ok());
    assert!(home.run(&["todo-list", "add", "UUU-undated"]).ok());

    let all = home.run(&["todo-list", "all"]);
    assert!(all.ok());
    let out = &all.stdout;
    let first = out.find("AAA-first-dated").expect("first dated task missing");
    let middle = out.find("MMM-middle-dated").expect("middle dated task missing");
    let last = out.find("ZZZ-last-dated").expect("last dated task missing");
    let undated = out.find("UUU-undated").expect("undated task missing");
    assert!(first < middle && middle < last && last < undated, "wrong order: {out}");
}

#[test]
fn tick_marks_done_and_removes_from_due() {
    // "Tick a task off: tick <uid>"
    // "Tasks not done, due at or before a moment: due <by-ms>. Times are Unix milliseconds."
    // crates/planning/todo-list/manifest.toml
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "Pay bills", "1000"]).ok());
    let uid = only_uid(home.path());

    let tick = home.run(&["todo-list", "tick", uid.as_str()]);
    assert!(tick.ok(), "tick failed: {}{}", tick.stdout, tick.stderr);

    let ics = read_ics(home.path());
    assert!(ics.contains("COMPLETED"), "a ticked task should be done in the file: {ics}");

    let all = home.run(&["todo-list", "all"]);
    assert!(stdout_mentions(&all.stdout, "Pay bills"), "all still lists every task: {}", all.stdout);

    let due = home.run(&["todo-list", "due", "2000"]);
    assert!(due.ok());
    assert!(!stdout_mentions(&due.stdout, "Pay bills"), "a done task is not 'not done': {}", due.stdout);
}

#[test]
fn change_updates_title_due_and_done_state() {
    // "Change a task's title, due date or done state: change <uid> [--title <title>] [--due <due-ms>|--no-due] [--done|--not-done]"
    // crates/planning/todo-list/manifest.toml
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "Old title"]).ok());
    let uid = only_uid(home.path());

    let changed = home.run(&[
        "todo-list",
        "change",
        uid.as_str(),
        "--title",
        "New title",
        "--due",
        "5000",
        "--done",
    ]);
    assert!(changed.ok(), "change failed: {}{}", changed.stdout, changed.stderr);

    let ics = read_ics(home.path());
    assert!(ics.contains("New title"), "new title should be stored: {ics}");
    assert!(!ics.contains("Old title"), "old title should be replaced: {ics}");
    assert!(ics.contains("DUE"), "new due date should be stored: {ics}");
    assert!(ics.contains("COMPLETED"), "done state should be stored: {ics}");

    let reverted = home.run(&["todo-list", "change", uid.as_str(), "--no-due", "--not-done"]);
    assert!(reverted.ok(), "change failed: {}{}", reverted.stdout, reverted.stderr);

    let ics = read_ics(home.path());
    assert!(ics.contains("New title"), "title should survive: {ics}");
    assert!(!ics.contains("DUE"), "--no-due should remove the due date: {ics}");
    assert!(!ics.contains("COMPLETED"), "--not-done should clear the done state: {ics}");
}

#[test]
fn tick_unknown_uid_reports_error_without_losing_data() {
    // "Errors are sent back as messages and never crash the crate."
    // docs/architecture.md
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "Keeper"]).ok());

    let bad = home.run(&["todo-list", "tick", "no-such-uid-xyz"]);
    assert!(!bad.ok(), "an unknown uid must fail");
    assert!(
        !bad.stdout.is_empty() || !bad.stderr.is_empty(),
        "an error message should be printed"
    );

    let all = home.run(&["todo-list", "all"]);
    assert!(all.ok());
    assert!(stdout_mentions(&all.stdout, "Keeper"), "existing tasks must survive: {}", all.stdout);
}

#[test]
fn add_without_title_is_an_error() {
    // "Add a task, not done: add <title> [<due-ms>]. Times are Unix milliseconds."
    // crates/planning/todo-list/manifest.toml
    let home = Home::new();
    let bad = home.run(&["todo-list", "add"]);
    assert!(!bad.ok(), "add with no title must fail");
    assert!(
        !bad.stdout.is_empty() || !bad.stderr.is_empty(),
        "an error message should be printed"
    );
}

#[test]
fn duplicate_titles_are_kept_as_two_tasks() {
    // "Tasks are stored as standard iCalendar to-dos, in a local file."
    // crates/planning/todo-list/README.md
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "Same title", "1000"]).ok());
    assert!(home.run(&["todo-list", "add", "Same title", "2000"]).ok());

    let all = home.run(&["todo-list", "all"]);
    assert!(all.ok());
    assert!(
        all.stdout.matches("Same title").count() >= 2,
        "both copies should be listed: {}",
        all.stdout
    );

    let ics = read_ics(home.path());
    assert_eq!(ics.matches("BEGIN:VTODO").count(), 2, "two separate to-dos expected: {ics}");
}

#[test]
fn unicode_and_odd_characters_survive_a_round_trip() {
    // "Tasks are stored as standard iCalendar to-dos, in a local file."
    // crates/planning/todo-list/README.md
    let home = Home::new();
    let title = "café ☕ 日本語 \"quoted\" #1 (urgent)!";

    let add = home.run(&["todo-list", "add", title]);
    assert!(add.ok(), "add failed: {}{}", add.stdout, add.stderr);

    let all = home.run(&["todo-list", "all"]);
    assert!(all.ok());
    assert!(
        stdout_mentions(&all.stdout, title),
        "the exact title should come back: {}",
        all.stdout
    );

    let ics = read_ics(home.path());
    assert!(ics.contains(title), "the exact title should be stored: {ics}");
}

#[test]
fn file_setting_accepts_an_absolute_path() {
    // "The .ics file of tasks, relative to the data folder unless absolute"
    // crates/planning/todo-list/manifest.toml
    let home = Home::new();
    let dir = home.path().join("testdata");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("custom.ics");
    let escaped = file
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    fs::write(
        home.path().join("config.toml"),
        format!("[todo-list]\nfile = \"{}\"\n", escaped),
    )
    .unwrap();

    let add = home.run(&["todo-list", "add", "Custom file task"]);
    assert!(add.ok(), "add failed: {}{}", add.stdout, add.stderr);

    let stored = fs::read_to_string(&file).expect("the absolute file should be used");
    assert!(stored.contains("Custom file task"), "{stored}");
    assert!(stored.contains("VTODO"), "{stored}");
    assert!(
        !ics_path(home.path()).exists(),
        "the default file must not be used when an absolute file is set"
    );
}

#[test]
fn due_and_all_on_empty_list_succeed() {
    // "Tasks not done, due at or before a moment: due <by-ms>. Times are Unix milliseconds."
    // "Every task, sorted by due date, with undated tasks last"
    // crates/planning/todo-list/manifest.toml
    let home = Home::new();

    let due = home.run(&["todo-list", "due", "1000"]);
    assert!(due.ok(), "due failed: {}{}", due.stdout, due.stderr);
    assert!(!stdout_mentions(&due.stdout, "VTODO"), "no tasks means no to-dos: {}", due.stdout);

    let all = home.run(&["todo-list", "all"]);
    assert!(all.ok(), "all failed: {}{}", all.stdout, all.stderr);
    assert!(!stdout_mentions(&all.stdout, "VTODO"), "no tasks means no to-dos: {}", all.stdout);
}

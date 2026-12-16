use std::path::{Path, PathBuf};

use doc_tests::Home;

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

macro_rules! run_ok {
    ($home:expr, [$($arg:expr),* $(,)?]) => {{
        let reply = ($home).run(&[$($arg),*]);
        assert!(
            reply.code == 0,
            "`{}` failed (exit {}):\nstdout: {}\nstderr: {}",
            [$($arg),*].join(" "),
            reply.code,
            reply.stdout,
            reply.stderr
        );
        reply
    }};
}

fn find_in_json(value: &serde_json::Value, needle: &str) -> bool {
    match value {
        serde_json::Value::String(text) => text.contains(needle),
        serde_json::Value::Array(items) => items.iter().any(|item| find_in_json(item, needle)),
        serde_json::Value::Object(map) => map.values().any(|item| find_in_json(item, needle)),
        _ => false,
    }
}

/// Whether `needle` is in the reply, raw or as a string inside the JSON.
fn shows(stdout: &str, needle: &str) -> bool {
    stdout.contains(needle)
        || serde_json::from_str::<serde_json::Value>(stdout)
            .map(|value| find_in_json(&value, needle))
            .unwrap_or(false)
}

fn ics_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            ics_files(&path, found);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("ics") {
            found.push(path);
        }
    }
}

fn calendar_path(home: &Home) -> PathBuf {
    let mut found = Vec::new();
    ics_files(home.path(), &mut found);
    assert_eq!(found.len(), 1, "expected exactly one .ics calendar, found {found:?}");
    found.remove(0)
}

fn calendar(home: &Home) -> String {
    let path = calendar_path(home);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

/// (summary, uid) of every to-do in an iCalendar file.
fn vtodos(ics: &str) -> Vec<(String, String)> {
    let unfolded = ics
        .replace("\r\n ", "")
        .replace("\n ", "")
        .replace("\r\n\t", "")
        .replace("\n\t", "");
    let mut todos = Vec::new();
    let mut inside = false;
    let mut summary: Option<String> = None;
    let mut uid: Option<String> = None;
    for raw in unfolded.lines() {
        let line = raw.trim_end_matches('\r');
        let upper = line.to_ascii_uppercase();
        if upper.as_str() == "BEGIN:VTODO" {
            inside = true;
            summary = None;
            uid = None;
        } else if upper.as_str() == "END:VTODO" {
            if inside {
                todos.push((
                    summary.take().unwrap_or_default(),
                    uid.take().unwrap_or_default(),
                ));
            }
            inside = false;
        } else if inside {
            if let Some((name, value)) = line.split_once(':') {
                match name.split(';').next().unwrap_or(name).to_ascii_uppercase().as_str() {
                    "SUMMARY" => summary = Some(value.to_string()),
                    "UID" => uid = Some(value.trim().to_string()),
                    _ => {}
                }
            }
        }
    }
    todos
}

fn uid_of(home: &Home, summary: &str) -> String {
    let ics = calendar(home);
    let todos = vtodos(&ics);
    let matching: Vec<&(String, String)> = todos
        .iter()
        .filter(|(title, _)| title.as_str() == summary)
        .collect();
    if matching.len() == 1 {
        return matching[0].1.clone();
    }
    if todos.len() == 1 {
        return todos[0].1.clone();
    }
    panic!("no single to-do titled {summary:?} in:\n{ics}");
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

// "Add a task, not done: add <title> [<due-ms>]. Times are Unix milliseconds."
//   - crates/planning/todo-list/manifest.toml
#[test]
fn add_puts_a_task_in_the_list() {
    let home = Home::new();
    run_ok!(home, ["todo-list", "add", "Buy milk"]);
    let all = run_ok!(home, ["todo-list", "all"]);
    assert!(
        shows(&all.stdout, "Buy milk"),
        "`all` does not show the added task:\n{}",
        all.stdout
    );
}

// "Tasks are stored as standard iCalendar to-dos, in a local file."
//   - crates/planning/todo-list/README.md
#[test]
fn tasks_are_stored_as_icalendar_vtodos_in_a_local_file() {
    let home = Home::new();
    run_ok!(home, ["todo-list", "add", "Water plants"]);
    let path = calendar_path(&home);
    assert!(
        path.starts_with(home.path()),
        "calendar is outside the data folder: {}",
        path.display()
    );
    let ics = std::fs::read_to_string(&path).unwrap();
    assert!(ics.contains("BEGIN:VCALENDAR"), "not an iCalendar object:\n{ics}");
    let todos = vtodos(&ics);
    assert_eq!(todos.len(), 1, "expected exactly one to-do:\n{ics}");
    assert_eq!(todos[0].0, "Water plants", "wrong to-do title:\n{ics}");
    assert!(!todos[0].1.is_empty(), "to-do has no UID:\n{ics}");
}

// "Every task, sorted by due date, with undated tasks last"
//   - crates/planning/todo-list/manifest.toml
#[test]
fn all_sorts_by_due_date_with_undated_tasks_last() {
    let home = Home::new();
    run_ok!(home, ["todo-list", "add", "Undated task"]);
    run_ok!(home, ["todo-list", "add", "Later task", "2000000"]);
    run_ok!(home, ["todo-list", "add", "Earlier task", "1000000"]);
    let all = run_ok!(home, ["todo-list", "all"]);
    let position = |needle: &str| {
        all.stdout
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} is missing from:\n{}", all.stdout))
    };
    assert!(
        position("Earlier task") < position("Later task"),
        "due dates are not sorted:\n{}",
        all.stdout
    );
    assert!(
        position("Later task") < position("Undated task"),
        "undated task is not last:\n{}",
        all.stdout
    );
}

// "Tasks not done, due at or before a moment: due <by-ms>. Times are Unix milliseconds."
//   - crates/planning/todo-list/manifest.toml
#[test]
fn due_lists_only_not_done_tasks_due_at_or_before_the_moment() {
    let home = Home::new();
    run_ok!(home, ["todo-list", "add", "At boundary", "5000"]);
    run_ok!(home, ["todo-list", "add", "Too late", "6000"]);
    run_ok!(home, ["todo-list", "add", "Someday maybe"]);

    let at = run_ok!(home, ["todo-list", "due", "5000"]);
    assert!(
        shows(&at.stdout, "At boundary"),
        "task due exactly at the moment is missing:\n{}",
        at.stdout
    );
    assert!(
        !shows(&at.stdout, "Too late"),
        "task due later is listed:\n{}",
        at.stdout
    );
    assert!(
        !shows(&at.stdout, "Someday maybe"),
        "undated task is listed as due:\n{}",
        at.stdout
    );

    let before = run_ok!(home, ["todo-list", "due", "4999"]);
    assert!(
        !shows(&before.stdout, "At boundary"),
        "task due later than the moment is listed:\n{}",
        before.stdout
    );
}

// "Tick a task off: tick <uid>"
//   - crates/planning/todo-list/manifest.toml
#[test]
fn tick_marks_a_task_done() {
    let home = Home::new();
    run_ok!(home, ["todo-list", "add", "Call dentist", "1000"]);
    let uid = uid_of(&home, "Call dentist");

    run_ok!(home, ["todo-list", "tick", uid.as_str()]);

    let due = run_ok!(home, ["todo-list", "due", "999999"]);
    assert!(
        !shows(&due.stdout, "Call dentist"),
        "ticked task is still due:\n{}",
        due.stdout
    );
    let all = run_ok!(home, ["todo-list", "all"]);
    assert!(
        shows(&all.stdout, "Call dentist"),
        "ticked task disappeared from `all`:\n{}",
        all.stdout
    );
}

// "Change a task's title, due date or done state: change <uid> [--title <title>] [--due <due-ms>|--no-due] [--done|--not-done]"
//   - crates/planning/todo-list/manifest.toml
#[test]
fn change_renames_a_task() {
    let home = Home::new();
    run_ok!(home, ["todo-list", "add", "Old name"]);
    let uid = uid_of(&home, "Old name");

    run_ok!(home, ["todo-list", "change", uid.as_str(), "--title", "New name"]);

    let all = run_ok!(home, ["todo-list", "all"]);
    assert!(shows(&all.stdout, "New name"), "new title is missing:\n{}", all.stdout);
    assert!(!shows(&all.stdout, "Old name"), "old title is still shown:\n{}", all.stdout);
}

// "Change a task's title, due date or done state: change <uid> [--title <title>] [--due <due-ms>|--no-due] [--done|--not-done]"
//   - crates/planning/todo-list/manifest.toml
#[test]
fn change_updates_done_state_and_due_date() {
    let home = Home::new();
    run_ok!(home, ["todo-list", "add", "Renew passport", "1000"]);
    let uid = uid_of(&home, "Renew passport");

    run_ok!(home, ["todo-list", "change", uid.as_str(), "--done"]);
    let done = run_ok!(home, ["todo-list", "due", "999999"]);
    assert!(
        !shows(&done.stdout, "Renew passport"),
        "done task is still due:\n{}",
        done.stdout
    );

    run_ok!(home, ["todo-list", "change", uid.as_str(), "--not-done"]);
    let undone = run_ok!(home, ["todo-list", "due", "999999"]);
    assert!(
        shows(&undone.stdout, "Renew passport"),
        "not-done task is not due:\n{}",
        undone.stdout
    );

    run_ok!(home, ["todo-list", "change", uid.as_str(), "--due", "2000"]);
    let too_early = run_ok!(home, ["todo-list", "due", "1500"]);
    assert!(
        !shows(&too_early.stdout, "Renew passport"),
        "changed due date is ignored:\n{}",
        too_early.stdout
    );

    run_ok!(home, ["todo-list", "change", uid.as_str(), "--no-due"]);
    let undated = run_ok!(home, ["todo-list", "due", "999999"]);
    assert!(
        !shows(&undated.stdout, "Renew passport"),
        "task with no due date is still due:\n{}",
        undated.stdout
    );

    let all = run_ok!(home, ["todo-list", "all"]);
    assert!(shows(&all.stdout, "Renew passport"), "task vanished:\n{}", all.stdout);
}

// "Keeps a list of tasks."
//   - crates/planning/todo-list/README.md
#[test]
fn the_same_title_twice_makes_two_independent_tasks() {
    let home = Home::new();
    run_ok!(home, ["todo-list", "add", "Mop floor", "1000"]);
    run_ok!(home, ["todo-list", "add", "Mop floor", "2000"]);

    let ics = calendar(&home);
    let todos = vtodos(&ics);
    assert_eq!(todos.len(), 2, "duplicate title was merged:\n{ics}");
    assert_ne!(todos[0].1, todos[1].1, "two tasks share a uid:\n{ics}");

    let uid = todos[0].1.clone();
    run_ok!(home, ["todo-list", "tick", uid.as_str()]);
    let due = run_ok!(home, ["todo-list", "due", "999999"]);
    assert!(
        shows(&due.stdout, "Mop floor"),
        "ticking one task removed the other:\n{}",
        due.stdout
    );
}

// "Add a task, not done: add <title> [<due-ms>]. Times are Unix milliseconds."
//   - crates/planning/todo-list/manifest.toml
#[test]
fn unicode_and_special_characters_survive_a_round_trip() {
    let home = Home::new();
    let title = "Café ☕ 日本語; milk, eggs & tea: 2";
    run_ok!(home, ["todo-list", "add", title]);
    let all = run_ok!(home, ["todo-list", "all"]);
    assert!(
        shows(&all.stdout, title),
        "title changed in the reply:\n{}",
        all.stdout
    );
}

// "Errors are sent back as messages and never crash the crate."
//   - docs/architecture.md
#[test]
fn commands_missing_their_arguments_fail_cleanly() {
    let home = Home::new();
    let cases: [&[&str]; 4] = [
        &["todo-list", "add"],
        &["todo-list", "tick"],
        &["todo-list", "due"],
        &["todo-list", "change"],
    ];
    for args in cases {
        let reply = home.run(args);
        assert!(
            reply.code != 0,
            "{args:?} unexpectedly succeeded:\n{}",
            reply.stdout
        );
        assert!(
            !reply.stderr.to_lowercase().contains("panic"),
            "{args:?} crashed:\n{}",
            reply.stderr
        );
    }
    let all = run_ok!(home, ["todo-list", "all"]);
    assert!(
        !shows(&all.stdout, "BEGIN:VTODO"),
        "a failed command stored a task:\n{}",
        all.stdout
    );
}

// "Every task, sorted by due date, with undated tasks last"
//   - crates/planning/todo-list/manifest.toml
#[test]
fn all_on_an_empty_list_succeeds_and_shows_no_tasks() {
    let home = Home::new();
    let all = run_ok!(home, ["todo-list", "all"]);
    assert!(
        !shows(&all.stdout, "BEGIN:VTODO"),
        "empty list shows a task:\n{}",
        all.stdout
    );
}

// "The .ics file of tasks, relative to the data folder unless absolute"
//   - crates/planning/todo-list/manifest.toml
#[test]
fn the_file_setting_can_point_the_calendar_elsewhere() {
    let home = Home::new();
    let folder = home.path().join("custom");
    std::fs::create_dir_all(&folder).unwrap();
    let target = folder.join("tasks.ics");
    let config = format!("[todo-list]\nfile = \"{}\"\n", target.display());
    std::fs::write(home.path().join("config.toml"), config).unwrap();

    run_ok!(home, ["todo-list", "add", "Configured task"]);

    assert!(
        target.exists(),
        "calendar was not written to {}",
        target.display()
    );
    let ics = std::fs::read_to_string(&target).unwrap();
    assert!(
        ics.contains("Configured task"),
        "task is missing from the configured file:\n{ics}"
    );
    let default = home.path().join("todo-list").join("todo.ics");
    assert!(
        !default.exists(),
        "the default calendar was written too: {}",
        default.display()
    );
}

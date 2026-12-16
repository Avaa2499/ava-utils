use doc_tests::Home;
use std::fs;

fn ics_default(home: &Home) -> std::path::PathBuf {
    home.path().join("todo-list").join("todo.ics")
}

fn content(home: &Home) -> String {
    fs::read_to_string(ics_default(home)).expect("todo.ics should exist under the crate's own folder")
}

fn first_uid(home: &Home) -> String {
    for line in content(home).lines() {
        let t = line.trim_start();
        if t.as_bytes().len() >= 4 && t.as_bytes()[..4].eq_ignore_ascii_case(b"UID:") {
            return t[4..].trim().to_string();
        }
    }
    panic!("no UID line found in todo.ics");
}

fn count_vtodos(s: &str) -> usize {
    s.to_lowercase().matches("begin:vtodo").count()
}

fn strings(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Array(a) => {
            for x in a {
                strings(x, out);
            }
        }
        serde_json::Value::Object(o) => {
            for (_, x) in o {
                strings(x, out);
            }
        }
        _ => {}
    }
}

// checks: "Tasks not done, due at or before a moment: due <by-ms>. Times are Unix milliseconds." (crates/planning/todo-list/manifest.toml)
#[test]
fn due_returns_only_not_done_tasks_due_at_or_before_the_moment() {
    let home = Home::new();
    // querying an empty list is still a normal answer
    assert!(home.run(&["todo-list", "due", "100000"]).ok());
    assert!(home.run(&["todo-list", "all"]).ok());

    assert!(home.run(&["todo-list", "add", "milk", "1000"]).ok());
    assert!(home.run(&["todo-list", "add", "later", "5000"]).ok());
    assert!(home.run(&["todo-list", "add", "undated"]).ok());

    let at = home.run(&["todo-list", "due", "1000"]);
    assert!(at.ok());
    assert!(at.stdout.contains("milk"), "due at exactly by-ms must be included: {}", at.stdout);
    assert!(!at.stdout.contains("later"), "task due later must not appear: {}", at.stdout);
    assert!(!at.stdout.contains("undated"), "task with no due date must not appear: {}", at.stdout);

    let before = home.run(&["todo-list", "due", "999"]);
    assert!(before.ok());
    assert!(!before.stdout.contains("milk"), "due before by-ms must be excluded: {}", before.stdout);

    let far = home.run(&["todo-list", "due", "999999999999"]);
    assert!(far.ok());
    assert!(far.stdout.contains("milk") && far.stdout.contains("later"));
    assert!(!far.stdout.contains("undated"));
}

// checks: "Tasks are stored as standard iCalendar to-dos, in a local file." (crates/planning/todo-list/README.md)
#[test]
fn added_task_is_written_as_an_icalendar_vtodo_in_the_crate_data_file() {
    let home = Home::new();
    let r = home.run(&["todo-list", "add", "buy eggs and milk", "123"]);
    assert!(r.ok());

    let p = ics_default(&home);
    assert!(p.exists(), "expected data file at {}", p.display());
    let s = fs::read_to_string(&p).unwrap().to_lowercase();
    assert!(s.contains("begin:vtodo") && s.contains("end:vtodo"), "standard iCalendar VTODO expected: {s}");
    assert!(s.contains("uid:"), "VTODO needs a UID per the standard: {s}");
    assert!(s.contains("summary"), "title expected in a SUMMARY property: {s}");
    assert!(s.contains("buy eggs and milk"), "title must be stored: {s}");
}

// checks: "Tick a task off: tick <uid>" (crates/planning/todo-list/manifest.toml)
#[test]
fn tick_marks_the_task_done_so_it_stops_showing_as_due() {
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "walk dog", "1000"]).ok());
    let uid = first_uid(&home);

    let t = home.run(&["todo-list", "tick", &uid]);
    assert!(t.ok());
    assert!(t.stdout.contains("walk dog"), "tick should give back the changed task: {}", t.stdout);

    let d = home.run(&["todo-list", "due", "999999999999"]);
    assert!(!d.stdout.contains("walk dog"), "a ticked task is done, so it is not due: {}", d.stdout);

    let a = home.run(&["todo-list", "all"]);
    assert!(a.stdout.contains("walk dog"), "all tasks still includes done ones: {}", a.stdout);
}

// checks: "Change a task's title, due date or done state: change <uid> [--title <title>] [--due <due-ms>|--no-due] [--done|--not-done]" (crates/planning/todo-list/manifest.toml)
#[test]
fn change_title_replaces_the_title_and_keeps_the_due_date() {
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "old name", "2000"]).ok());
    let uid = first_uid(&home);

    let c = home.run(&["todo-list", "change", &uid, "--title", "new name"]);
    assert!(c.ok());
    assert!(c.stdout.contains("new name"), "change should give back the changed task: {}", c.stdout);

    let a = home.run(&["todo-list", "all"]);
    assert!(a.stdout.contains("new name"));
    assert!(!a.stdout.contains("old name"), "old title should be gone: {}", a.stdout);

    let d = home.run(&["todo-list", "due", "2000"]);
    assert!(d.stdout.contains("new name"), "title change must not drop the due date: {}", d.stdout);
}

// checks: "Change a task's title, due date or done state: change <uid> [--title <title>] [--due <due-ms>|--no-due] [--done|--not-done]" (crates/planning/todo-list/manifest.toml)
#[test]
fn change_done_and_not_done_flags_move_the_task_between_due_lists() {
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "flags", "500"]).ok());
    let uid = first_uid(&home);

    let d1 = home.run(&["todo-list", "change", &uid, "--done"]);
    assert!(d1.ok());
    assert!(!home.run(&["todo-list", "due", "999999999999"]).stdout.contains("flags"), "--done must make it not due");

    let d2 = home.run(&["todo-list", "change", &uid, "--not-done"]);
    assert!(d2.ok());
    assert!(home.run(&["todo-list", "due", "999999999999"]).stdout.contains("flags"), "--not-done must make it due again");
}

// checks: "Change a task's title, due date or done state: change <uid> [--title <title>] [--due <due-ms>|--no-due] [--done|--not-done]" (crates/planning/todo-list/manifest.toml)
#[test]
fn change_no_due_and_due_flags_set_and_clear_the_due_date() {
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "flex", "3000"]).ok());
    let uid = first_uid(&home);
    assert!(home.run(&["todo-list", "due", "4000"]).stdout.contains("flex"));

    let c = home.run(&["todo-list", "change", &uid, "--no-due"]);
    assert!(c.ok());
    assert!(!home.run(&["todo-list", "due", "999999999999"]).stdout.contains("flex"), "--no-due clears the due date");
    assert!(home.run(&["todo-list", "all"]).stdout.contains("flex"), "--no-due must not delete the task");

    let c2 = home.run(&["todo-list", "change", &uid, "--due", "100"]);
    assert!(c2.ok());
    assert!(home.run(&["todo-list", "due", "100"]).stdout.contains("flex"), "--due sets a new due date");
}

// checks: "Every task, sorted by due date, with undated tasks last" (crates/planning/todo-list/manifest.toml)
#[test]
fn all_lists_tasks_sorted_by_due_date_with_undated_last() {
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "z-late", "900"]).ok());
    assert!(home.run(&["todo-list", "add", "a-early", "100"]).ok());
    assert!(home.run(&["todo-list", "add", "u-undated"]).ok());
    assert!(home.run(&["todo-list", "add", "c-mid", "500"]).ok());

    let r = home.run(&["todo-list", "all"]);
    assert!(r.ok());
    let out = &r.stdout;
    let pos = |s: &str| out.find(s).unwrap_or_else(|| panic!("missing {s} in all output: {out}"));
    assert!(pos("a-early") < pos("c-mid"), "earlier due date must come first");
    assert!(pos("c-mid") < pos("z-late"), "due dates must be ascending");
    assert!(pos("z-late") < pos("u-undated"), "undated tasks must be last");
}

// checks: "Keeps a list of tasks." (crates/planning/todo-list/README.md)
#[test]
fn adding_the_same_title_twice_keeps_two_separate_tasks() {
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "milk", "10"]).ok());
    assert!(home.run(&["todo-list", "add", "milk", "20"]).ok());

    assert_eq!(count_vtodos(&content(&home)), 2, "a list of tasks keeps both entries");

    let r = home.run(&["todo-list", "all"]);
    assert!(r.ok());
    let mut vals = Vec::new();
    strings(&r.json(), &mut vals);
    assert!(
        vals.iter().filter(|s| s.as_str() == "milk").count() >= 2,
        "all should report both tasks: ok={} stdout={:?} stderr={:?}",
        r.ok(),
        r.stdout,
        r.stderr
    );
}

// checks: "Add a task, not done: add <title> [<due-ms>]. Times are Unix milliseconds." (crates/planning/todo-list/manifest.toml)
#[test]
fn add_accepts_unicode_titles_and_reports_them_back() {
    let home = Home::new();
    let title = "nathan's über 🚀 测试";
    let r = home.run(&["todo-list", "add", title, "77"]);
    assert!(r.ok());
    assert!(r.stdout.contains(title), "reply should carry the added task: {}", r.stdout);

    let a = home.run(&["todo-list", "all"]);
    assert!(a.stdout.contains(title));
    assert!(a.stdout.contains("nathan's"), "apostrophe must survive round-trip");

    let d = home.run(&["todo-list", "due", "77"]);
    assert!(d.stdout.contains(title), "unicode task with a due date is due at that moment");

    let s = content(&home);
    assert!(s.contains("über") && s.contains("测试") && s.contains("🚀"), "unicode stored as-is in the .ics: {s}");
}

// checks: "Errors are sent back as messages and never crash the crate." (docs/architecture.md)
#[test]
fn unknown_uid_is_an_error_and_changes_nothing() {
    let home = Home::new();
    assert!(home.run(&["todo-list", "add", "real", "10"]).ok());

    let t = home.run(&["todo-list", "tick", "nonexistent-uid-xyz"]);
    assert!(!t.ok(), "tick of a missing uid must not succeed");
    assert!(!t.stderr.to_lowercase().contains("panic"), "no crash: {:?}", t.stderr);
    assert!(
        !(t.stderr.is_empty() && t.stdout.is_empty()),
        "an error message is expected: ok={} stdout={:?} stderr={:?}",
        t.ok(),
        t.stdout,
        t.stderr
    );

    let c = home.run(&["todo-list", "change", "nonexistent-uid-xyz", "--title", "x"]);
    assert!(!c.ok(), "change of a missing uid must not succeed");
    assert!(!c.stderr.to_lowercase().contains("panic"), "no crash: {:?}", c.stderr);

    assert_eq!(count_vtodos(&content(&home)), 1, "the stored list must be untouched by the failed commands");
    assert!(home.run(&["todo-list", "all"]).stdout.contains("real"));
}

// checks: "Errors are sent back as messages and never crash the crate." (docs/architecture.md)
#[test]
fn empty_title_and_missing_arguments_never_panic_the_crate() {
    let home = Home::new();

    for args in [
        vec!["todo-list", "add", ""],
        vec!["todo-list", "add"],
        vec!["todo-list", "due"],
        vec!["todo-list", "tick"],
        vec!["todo-list", "change"],
        vec!["todo-list", "not-a-command"],
    ] {
        let r = home.run(&args);
        assert!(
            !r.stderr.to_lowercase().contains("panic") && !r.stdout.to_lowercase().contains("panicked"),
            "{0:?} must not crash: ok={1} stdout={2:?} stderr={3:?}",
            args,
            r.ok(),
            r.stdout,
            r.stderr
        );
    }
}

// checks: "The .ics file of tasks, relative to the data folder unless absolute" (crates/planning/todo-list/manifest.toml)
#[test]
fn file_setting_honours_absolute_and_relative_paths() {
    let home = Home::new();

    // absolute path
    let target = home.path().join("custom-tasks.ics");
    fs::write(
        home.path().join("config.toml"),
        format!("[todo-list]\nfile = \"{}\"\n", target.to_string_lossy()),
    )
    .unwrap();
    assert!(home.run(&["todo-list", "add", "abs path task", "1"]).ok());
    assert!(target.exists(), "tasks must land at the configured absolute path");
    let s = fs::read_to_string(&target).unwrap().to_lowercase();
    assert!(s.contains("begin:vtodo") && s.contains("abs path task"));
    assert!(!ics_default(&home).exists(), "the default file must not be used when the setting overrides it");

    // relative path: resolved against the crate's data folder
    fs::write(home.path().join("config.toml"), "[todo-list]\nfile = \"rel-tasks.ics\"\n").unwrap();
    assert!(home.run(&["todo-list", "add", "rel path task", "2"]).ok());
    let rel = home.path().join("todo-list").join("rel-tasks.ics");
    assert!(rel.exists(), "a relative file setting is relative to the data folder");
    assert!(fs::read_to_string(&rel).unwrap().to_lowercase().contains("rel path task"));
}

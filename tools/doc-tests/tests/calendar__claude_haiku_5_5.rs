use doc_tests::Home;
use serde_json::Value;
use std::fs;
use std::path::Path;

const T0: &str = "1800000000000";
const T1: &str = "1800003600000";

fn json_has(v: &Value, needle: &str) -> bool {
    match v {
        Value::String(s) => s.contains(needle),
        Value::Array(a) => a.iter().any(|x| json_has(x, needle)),
        Value::Object(m) => m.iter().any(|(k, x)| k.contains(needle) || json_has(x, needle)),
        _ => false,
    }
}

fn shows(stdout: &str, needle: &str) -> bool {
    stdout.contains(needle)
        || serde_json::from_str::<Value>(stdout)
            .map(|v| json_has(&v, needle))
            .unwrap_or(false)
}

fn read_ics(path: &Path) -> String {
    fs::read_to_string(path).expect("ics file missing")
}

// docs/architecture.md: "Each crate has its own folder next to the program file, named after the crate (e.g. `calendar/`)."
#[test]
fn add_creates_file_in_calendar_folder() {
    let home = Home::new();
    let r = home.run(&["calendar", "add", "dentist", T0, T1]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    assert!(home.path().join("calendar").join("calendar.ics").is_file());
}

// crates/planning/calendar/README.md: "Reads and writes standard calendar data (iCalendar), in a local file."
#[test]
fn stored_file_is_icalendar() {
    let home = Home::new();
    let r = home.run(&["calendar", "add", "dentist", T0, T1]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    let ics = read_ics(&home.path().join("calendar").join("calendar.ics"));
    assert!(ics.contains("BEGIN:VCALENDAR"));
    assert!(ics.contains("BEGIN:VEVENT"));
    assert!(ics.contains("SUMMARY:dentist"));
}

// docs/rules.md: "A crate's answer depends only on what it is asked and how things are right now, never on who asked before."
#[test]
fn between_on_empty_calendar_succeeds() {
    let home = Home::new();
    let r = home.run(&["calendar", "between", "0", "9999999999999"]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    assert!(!shows(&r.stdout, "dentist"));
}

// docs/rules.md: "A crate's answer depends only on what it is asked and how things are right now, never on who asked before."
#[test]
fn between_reflects_add_immediately() {
    let home = Home::new();
    let before = home.run(&["calendar", "between", "0", "9999999999999"]);
    assert!(before.ok(), "stderr: {}", before.stderr);
    assert!(!shows(&before.stdout, "lunch"));

    let add = home.run(&["calendar", "add", "lunch", T0, T1]);
    assert!(add.ok(), "stderr: {}", add.stderr);

    let after = home.run(&["calendar", "between", "0", "9999999999999"]);
    assert!(after.ok(), "stderr: {}", after.stderr);
    assert!(shows(&after.stdout, "lunch"));
}

// crates/planning/calendar/manifest.toml: "Events overlapping a time range, sorted by start: between <from-ms> <to-ms>"
#[test]
fn between_lists_events_sorted_by_start() {
    let home = Home::new();
    assert!(home.run(&["calendar", "add", "late-meeting", "1800000200000", "1800000300000"]).ok());
    assert!(home.run(&["calendar", "add", "early-meeting", "1800000100000", "1800000150000"]).ok());
    let r = home.run(&["calendar", "between", "1800000000000", "1800000900000"]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    let early = r.stdout.find("early-meeting");
    let late = r.stdout.find("late-meeting");
    assert!(early.is_some() && late.is_some(), "stdout: {}", r.stdout);
    assert!(early < late, "stdout: {}", r.stdout);
}

// crates/planning/calendar/manifest.toml: "Events overlapping a time range, sorted by start: between <from-ms> <to-ms>"
#[test]
fn between_includes_overlapping_and_excludes_outside() {
    let home = Home::new();
    assert!(home.run(&["calendar", "add", "inside", T0, T1]).ok());
    assert!(home.run(&["calendar", "add", "spanning", "1799000000000", "1800000500000"]).ok());
    assert!(home.run(&["calendar", "add", "outside", "1900000000000", "1900003600000"]).ok());
    let r = home.run(&["calendar", "between", "1800000000000", "1800001000000"]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    assert!(shows(&r.stdout, "inside"));
    assert!(shows(&r.stdout, "spanning"));
    assert!(!shows(&r.stdout, "outside"));
}

// crates/planning/calendar/manifest.toml: "Add an event at whole-second precision: add <title> <start-ms> [<end-ms>] [--place <place>]"
#[test]
fn add_keeps_unicode_title_and_place() {
    let home = Home::new();
    let add = home.run(&[
        "calendar", "add", "Café 会議 ☕, part 2; ok", T0, T1, "--place", "Zürich Room 3",
    ]);
    assert!(add.ok(), "stderr: {}", add.stderr);
    let r = home.run(&["calendar", "between", "0", "9999999999999"]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    assert!(shows(&r.stdout, "会議"), "stdout: {}", r.stdout);
    assert!(shows(&r.stdout, "Zürich Room 3"), "stdout: {}", r.stdout);
}

// crates/planning/calendar/README.md: "It never deletes or moves events unless asked."
#[test]
fn adding_events_never_removes_earlier_ones() {
    let home = Home::new();
    assert!(home.run(&["calendar", "add", "keep-a", T0, T1]).ok());
    assert!(home.run(&["calendar", "add", "keep-b", "1900000000000", "1900003600000"]).ok());
    assert!(home.run(&["calendar", "add", "keep-c", "1800000000000", "1800000600000"]).ok());
    let r = home.run(&["calendar", "between", "0", "9999999999999"]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    assert!(shows(&r.stdout, "keep-a"));
    assert!(shows(&r.stdout, "keep-b"));
    assert!(shows(&r.stdout, "keep-c"));
    let ics = read_ics(&home.path().join("calendar").join("calendar.ics"));
    assert_eq!(ics.matches("BEGIN:VEVENT").count(), 3);
}

// crates/planning/calendar/manifest.toml: "The .ics file, relative to the data folder unless absolute"
#[test]
fn absolute_file_setting_is_used() {
    let home = Home::new();
    let custom_dir = home.path().join("custom");
    fs::create_dir_all(&custom_dir).unwrap();
    let target = custom_dir.join("abs.ics");
    fs::write(
        home.path().join("config.toml"),
        format!("[calendar]\nfile = \"{}\"\n", target.display()),
    )
    .unwrap();
    let r = home.run(&["calendar", "add", "dentist", T0, T1]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    assert!(target.is_file());
    assert!(!home.path().join("calendar").join("calendar.ics").exists());
}

// crates/planning/calendar/manifest.toml: "The .ics file, relative to the data folder unless absolute"
#[test]
fn relative_file_setting_goes_in_calendar_folder() {
    let home = Home::new();
    fs::write(home.path().join("config.toml"), "[calendar]\nfile = \"work.ics\"\n").unwrap();
    let r = home.run(&["calendar", "add", "dentist", T0, T1]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    assert!(home.path().join("calendar").join("work.ics").is_file());
    assert!(!home.path().join("calendar").join("calendar.ics").exists());
}

// docs/architecture.md: "Log files live in a `logs` folder inside the crate's own folder (e.g. `calendar/logs/`)."
#[test]
fn log_written_in_calendar_logs_folder() {
    let home = Home::new();
    let r = home.run(&["calendar", "add", "dentist", T0, T1]);
    assert!(r.ok(), "stderr: {}", r.stderr);
    let logs = home.path().join("calendar").join("logs");
    let mut found = false;
    for entry in fs::read_dir(&logs).expect("logs folder missing") {
        let p = entry.unwrap().path();
        if p.is_file() && fs::read_to_string(&p).unwrap_or_default().contains("calendar") {
            found = true;
        }
    }
    assert!(found, "no log line mentioning calendar in {}", logs.display());
}

// docs/architecture.md: "Errors are sent back as messages and never crash the crate."
// docs/architecture.md: "Exit code `2` means bad arguments or an unknown crate."
#[test]
fn bad_input_does_not_crash_crate() {
    let home = Home::new();
    let bad1 = home.run(&["calendar", "between", "abc", "def"]);
    let bad2 = home.run(&["calendar", "add"]);
    for (r, error) in [
        (&bad1, "\"abc\" is not a time"),
        (&bad2, "wrong number of arguments for add"),
    ] {
        assert!(!r.stdout.contains("panicked"), "stdout: {}", r.stdout);
        assert!(!r.stderr.contains("panicked"), "stderr: {}", r.stderr);
        assert_eq!(
            r.code, 2,
            "bad input is a bad argument and must exit with code 2: stdout={} stderr={}",
            r.stdout, r.stderr
        );
        assert!(
            r.stdout.is_empty(),
            "bad input must not produce a reply: {}",
            r.stdout
        );
        assert!(
            r.stderr.contains(error),
            "an argument error must reach the user: {}",
            r.stderr
        );
    }
    let good = home.run(&["calendar", "add", "dentist", T0, T1]);
    assert!(good.ok(), "stderr: {}", good.stderr);
}

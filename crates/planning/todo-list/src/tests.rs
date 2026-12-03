use super::*;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "todo-test-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn file(&self, name: &str, content: &str) -> PathBuf {
        let p = self.0.join(name);
        fs::write(&p, content).unwrap();
        p
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn d(y: i32, m: u8, day: u8) -> Date {
    Date::new(y, m, day).unwrap()
}

const SAMPLE: &str = "BEGIN:VCALENDAR\r
VERSION:2.0\r
PRODID:-//test//EN\r
BEGIN:VTODO\r
UID:milk\r
SUMMARY:Buy milk\r
DUE;VALUE=DATE:20261203\r
BEGIN:VALARM\r
ACTION:DISPLAY\r
DESCRIPTION:Milk!\r
TRIGGER:-PT15M\r
END:VALARM\r
X-CUSTOM:keep me\r
END:VTODO\r
BEGIN:VTODO\r
UID:taxes\r
SUMMARY:Taxes\r
DUE:20261215T170000Z\r
END:VTODO\r
BEGIN:VTODO\r
UID:old\r
SUMMARY:Old thing\r
DUE;VALUE=DATE:20261101\r
STATUS:COMPLETED\r
COMPLETED:20261102T080000Z\r
END:VTODO\r
BEGIN:VTODO\r
UID:broken\r
DUE:tomorrow\r
END:VTODO\r
BEGIN:VTODO\r
UID:someday\r
SUMMARY:Learn piano\r
END:VTODO\r
BEGIN:VEVENT\r
UID:not-a-task\r
DTSTART:20261203T090000Z\r
END:VEVENT\r
END:VCALENDAR\r
";

#[test]
fn reads_all_tasks_and_reports_broken_one() {
    let t = TempDir::new("all");
    let p = t.file("todo.ics", SAMPLE);
    let (tasks, problems) = all_tasks(&p).unwrap();
    let titles: Vec<_> = tasks.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["Old thing", "Buy milk", "Taxes", "Learn piano"]);
    assert!(tasks[0].done);
    assert!(!tasks[1].done);
    assert_eq!(tasks[1].due, Some(Moment::date(d(2026, 12, 3))));
    assert_eq!(tasks[3].due, None);
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].line, 27);
}

#[test]
fn missing_file_is_empty_list() {
    let t = TempDir::new("missing");
    let (tasks, problems) = all_tasks(&t.0.join("none.ics")).unwrap();
    assert!(tasks.is_empty() && problems.is_empty());
}

#[test]
fn due_by_skips_done_and_undated() {
    let t = TempDir::new("due");
    let p = t.file("todo.ics", SAMPLE);
    let titles = |by: Moment| -> Vec<String> {
        due_by(&p, &by)
            .unwrap()
            .0
            .into_iter()
            .map(|t| t.title)
            .collect()
    };
    assert!(titles(Moment::date(d(2026, 12, 2))).is_empty());
    let morning = Moment::at(d(2026, 12, 3), Time::new(9, 0, 0).unwrap(), Zone::Floating);
    assert_eq!(titles(morning), ["Buy milk"]);
    assert_eq!(titles(Moment::date(d(2027, 1, 1))), ["Buy milk", "Taxes"]);
}

fn task(title: &str, due: Option<Moment>) -> NewTask {
    NewTask {
        title: title.into(),
        due,
    }
}

#[test]
fn add_creates_list_and_reads_back() {
    let t = TempDir::new("addnew");
    let p = t.0.join("todo.ics");
    let a = add_task(
        &p,
        task("Call mum, today", Some(Moment::date(d(2026, 12, 4)))),
    )
    .unwrap();
    let b = add_task(&p, task("Someday", None)).unwrap();
    assert_ne!(a.uid, b.uid);
    let (tasks, problems) = all_tasks(&p).unwrap();
    assert!(problems.is_empty());
    assert_eq!(tasks, vec![a, b]);
}

#[test]
fn add_keeps_every_other_byte() {
    let t = TempDir::new("addkeep");
    let p = t.file("todo.ics", SAMPLE);
    add_task(&p, task("New", None)).unwrap();
    let after = fs::read_to_string(&p).unwrap();
    let cut = SAMPLE.rfind("END:VCALENDAR").unwrap();
    assert!(after.starts_with(&SAMPLE[..cut]));
    assert!(after.ends_with("END:VTODO\r\nEND:VCALENDAR\r\n"));
    assert_eq!(all_tasks(&p).unwrap().0.len(), 5);
    assert_eq!(fs::read_dir(&t.0).unwrap().count(), 1, "no temp files left");
}

#[test]
fn add_refuses_bad_input_and_unknown_files() {
    let t = TempDir::new("addbad");
    let p = t.0.join("todo.ics");
    assert!(matches!(
        add_task(&p, task(" ", None)),
        Err(Error::BadInput(_))
    ));
    let bad_zone = Moment::at(
        d(2026, 1, 1),
        Time::new(1, 0, 0).unwrap(),
        Zone::Tzid(String::new()),
    );
    assert!(matches!(
        add_task(&p, task("x", Some(bad_zone))),
        Err(Error::BadInput(_))
    ));
    assert!(!p.exists());
    let junk = t.file("junk.ics", "not a calendar");
    assert!(matches!(
        add_task(&junk, task("x", None)),
        Err(Error::NotACalendar { .. })
    ));
    assert_eq!(fs::read_to_string(&junk).unwrap(), "not a calendar");
}

fn change(uid: &str) -> TaskChange {
    TaskChange {
        uid: uid.into(),
        ..TaskChange::default()
    }
}

#[test]
fn tick_off_keeps_alarm_and_unknown_lines() {
    let t = TempDir::new("tick");
    let p = t.file("todo.ics", SAMPLE);
    let done = change_task(
        &p,
        TaskChange {
            done: Some(true),
            ..change("milk")
        },
    )
    .unwrap();
    assert!(done.done);
    assert_eq!(done.title, "Buy milk");
    assert_eq!(done.due, Some(Moment::date(d(2026, 12, 3))));
    let after = fs::read_to_string(&p).unwrap();
    for keep in [
        "X-CUSTOM:keep me",
        "TRIGGER:-PT15M",
        "UID:broken\r\nDUE:tomorrow",
    ] {
        assert!(after.contains(keep), "{keep}");
    }
    assert!(after.contains("STATUS:COMPLETED\r\nCOMPLETED:"));
    assert!(after.contains("SEQUENCE:1"));
    // Everything after the changed task is untouched.
    let tail = &SAMPLE[SAMPLE.find("BEGIN:VTODO\r\nUID:taxes").unwrap()..];
    assert!(after.ends_with(tail));
    let (tasks, problems) = all_tasks(&p).unwrap();
    assert_eq!(tasks.len(), 4);
    assert_eq!(problems.len(), 1);
    assert!(
        due_by(&p, &Moment::date(d(2026, 12, 31)))
            .unwrap()
            .0
            .iter()
            .all(|t| t.title != "Buy milk")
    );
}

#[test]
fn change_title_due_and_undo_done() {
    let t = TempDir::new("change");
    let p = t.file("todo.ics", SAMPLE);
    let c = change_task(
        &p,
        TaskChange {
            title: Some("File taxes".into()),
            due: Some(None),
            ..change("taxes")
        },
    )
    .unwrap();
    assert_eq!(c.title, "File taxes");
    assert_eq!(c.due, None);
    let c = change_task(
        &p,
        TaskChange {
            done: Some(false),
            due: Some(Some(Moment::date(d(2027, 1, 1)))),
            ..change("old")
        },
    )
    .unwrap();
    assert!(!c.done);
    let after = fs::read_to_string(&p).unwrap();
    assert!(!after.contains("COMPLETED:20261102"));
    let (tasks, _) = all_tasks(&p).unwrap();
    assert_eq!(
        tasks.iter().find(|t| t.uid.as_deref() == Some("old")),
        Some(&c)
    );
    // Changing twice bumps the sequence again.
    change_task(
        &p,
        TaskChange {
            done: Some(true),
            ..change("old")
        },
    )
    .unwrap();
    assert!(fs::read_to_string(&p).unwrap().contains("SEQUENCE:2"));
}

#[test]
fn change_errors_leave_file_alone() {
    let t = TempDir::new("changebad");
    let p = t.file("todo.ics", SAMPLE);
    assert!(matches!(
        change_task(
            &p,
            TaskChange {
                done: Some(true),
                ..change("nope")
            }
        ),
        Err(Error::NotFound { .. })
    ));
    assert!(matches!(
        change_task(
            &p,
            TaskChange {
                title: Some(" ".into()),
                ..change("milk")
            }
        ),
        Err(Error::BadInput(_))
    ));
    // The broken task cannot be read back unless its bad DUE is replaced.
    assert!(matches!(
        change_task(
            &p,
            TaskChange {
                done: Some(true),
                ..change("broken")
            }
        ),
        Err(Error::BadInput(_))
    ));
    assert_eq!(fs::read_to_string(&p).unwrap(), SAMPLE);
    let fixed = change_task(
        &p,
        TaskChange {
            due: Some(Some(Moment::date(d(2026, 12, 24)))),
            ..change("broken")
        },
    )
    .unwrap();
    assert_eq!(fixed.due, Some(Moment::date(d(2026, 12, 24))));
    assert!(all_tasks(&p).unwrap().1.is_empty());
}

#[test]
fn run_dispatches() {
    let t = TempDir::new("run");
    let p = t.0.join("todo.ics");
    let due = Moment::date(d(2026, 12, 4));
    let Response::Added(task) = run(&p, Request::Add(task("A", Some(due.clone())))).unwrap() else {
        panic!("wrong response")
    };
    let Response::Tasks { tasks, .. } = run(&p, Request::Due { by: due.clone() }).unwrap() else {
        panic!("wrong response")
    };
    assert_eq!(tasks, vec![task.clone()]);
    let uid = task.uid.unwrap();
    let Response::Changed(ticked) = run(&p, Request::Tick { uid }).unwrap() else {
        panic!("wrong response")
    };
    assert!(ticked.done);
    let Response::Tasks { tasks, .. } = run(&p, Request::Due { by: due }).unwrap() else {
        panic!("wrong response")
    };
    assert!(tasks.is_empty());
    let Response::Tasks { tasks, .. } = run(&p, Request::All).unwrap() else {
        panic!("wrong response")
    };
    assert_eq!(tasks, vec![ticked]);
}

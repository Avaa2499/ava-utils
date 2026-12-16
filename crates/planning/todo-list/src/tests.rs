use super::*;
use au_core::TestCtx;
use std::io::Write;
use std::path::PathBuf;

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("au-todo-{}", cards::new_uid()));
        fs::create_dir(&folder).unwrap();
        Self(TestCtx::new(folder))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.data_dir.join(name)
    }

    fn call(&mut self, id: &str, request: Request) -> Result<Response, Error> {
        self.0.job_id = id.into();
        run(request, &mut self.0)
    }

    fn seed(&mut self, id: &str, due_ms: Option<i64>) -> Task {
        let Response::Added { task, .. } = self.call(id, add(id, due_ms)).unwrap() else {
            panic!("expected added task");
        };
        task
    }

    fn list(&mut self, request: Request) -> Vec<Task> {
        let Response::Tasks { tasks, unreadable } = self.call("read", request).unwrap() else {
            panic!("expected a task list");
        };
        assert!(unreadable.is_empty(), "{unreadable:?}");
        tasks
    }

    fn setting(&mut self, name: &str, value: &str) {
        self.0.settings.insert(name.into(), value.into());
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

fn add(title: &str, due_ms: Option<i64>) -> Request {
    Request::Add {
        title: title.into(),
        due_ms,
    }
}

fn change(uid: &str, title: Option<&str>, due: DueChange, done: Option<bool>) -> Request {
    Request::Change {
        uid: uid.into(),
        title: title.map(str::to_owned),
        due,
        done,
    }
}

fn tick(uid: &str) -> Request {
    Request::Tick { uid: uid.into() }
}

fn age(path: &Path, seconds: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn writes_standard_vtodo_and_round_trips_text_and_milliseconds() {
    let mut scratch = Scratch::new();
    let title = format!("é,;\\\n{}", "🌳".repeat(40));
    let Response::Added { task, .. } = scratch.call("add", add(&title, Some(-1))).unwrap() else {
        panic!("expected added task");
    };
    assert_eq!(task.title, title);
    let data = fs::read_to_string(scratch.path("todo.ics")).unwrap();
    assert!(data.contains("BEGIN:VCALENDAR\r\nVERSION:2.0"));
    assert!(data.contains("BEGIN:VTODO\r\nUID:"));
    assert!(data.contains("\r\nDTSTAMP:"));
    assert!(data.contains("\r\nDUE:19691231T235959Z\r\n"));
    assert!(data.lines().all(|line| line.len() <= 75));
    assert_eq!(scratch.list(Request::All), vec![task]);
    assert!(scratch.0.progress_calls > 0);
}

#[test]
fn reads_an_empty_file_and_one_with_a_byte_order_mark() {
    let mut scratch = Scratch::new();
    fs::write(scratch.path("todo.ics"), "").unwrap();
    assert!(scratch.list(Request::All).is_empty());
    let task = scratch.seed("after empty", None);
    assert_eq!(scratch.list(Request::All), vec![task]);
    let data = fs::read_to_string(scratch.path("todo.ics")).unwrap();
    fs::write(scratch.path("todo.ics"), format!("\u{feff}{data}")).unwrap();
    assert_eq!(scratch.list(Request::All).len(), 1);
}

#[test]
fn reads_named_zone_and_floating_due_times() {
    let mut scratch = Scratch::new();
    fs::write(
        scratch.path("todo.ics"),
        concat!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n",
            "BEGIN:VTODO\r\nUID:london\r\n",
            "DUE;TZID=Europe/London:20250701T090000\r\nEND:VTODO\r\n",
            "BEGIN:VTODO\r\nUID:floating\r\n",
            "DUE:20250701T090000\r\nEND:VTODO\r\n",
            "END:VCALENDAR\r\n"
        ),
    )
    .unwrap();
    let tasks = scratch.list(Request::All);
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].uid, "london");
    assert_eq!(tasks[0].due_ms, Some(1_751_356_800_000));
    assert_eq!(tasks[1].uid, "floating");
    assert_eq!(tasks[1].due_ms, Some(1_751_360_400_000));
}

#[test]
fn lists_all_and_only_open_tasks_due_by_the_cutoff() {
    let mut scratch = Scratch::new();
    assert!(scratch.list(Request::All).is_empty());
    let undated = scratch.seed("undated", None);
    let late = scratch.seed("late", Some(601));
    let early = scratch.seed("early", Some(600));
    let done = scratch.seed("done", Some(500));
    scratch.call("tick", tick(&done.uid)).unwrap();
    assert_eq!(scratch.list(Request::Due { by_ms: 600 })[0], early);
    assert_eq!(scratch.list(Request::Due { by_ms: 600 }).len(), 1);
    let all = scratch.list(Request::All);
    assert_eq!(
        all.iter().map(|task| &task.uid).collect::<Vec<_>>(),
        [&done.uid, &early.uid, &late.uid, &undated.uid]
    );
    assert!(all[0].done);
}

#[test]
fn changes_title_due_and_done_independently() {
    let mut scratch = Scratch::new();
    let original = scratch.seed("original", Some(1_000));
    scratch.call("tick", tick(&original.uid)).unwrap();
    scratch
        .call(
            "edit",
            change(
                &original.uid,
                Some("Edited\r\nnext"),
                DueChange::Clear,
                Some(false),
            ),
        )
        .unwrap();
    let all = scratch.list(Request::All);
    assert_eq!(
        all,
        vec![Task {
            uid: original.uid.clone(),
            title: "Edited\nnext".into(),
            due_ms: None,
            done: false
        }]
    );
    scratch
        .call(
            "set",
            change(&original.uid, None, DueChange::Set(600), None),
        )
        .unwrap();
    assert_eq!(scratch.list(Request::All)[0].due_ms, Some(600));
}

#[test]
fn replays_add_change_and_tick_after_later_writes() {
    let mut scratch = Scratch::new();
    let initial = scratch.call("../add", add("Original", None)).unwrap();
    let Response::Added { task, .. } = &initial else {
        panic!("expected added task");
    };
    let edit = || change(&task.uid, Some("Edited"), DueChange::Keep, None);
    let changed = scratch.call("edit", edit()).unwrap();
    let ticked = scratch.call("tick", tick(&task.uid)).unwrap();
    scratch
        .call(
            "later",
            change(&task.uid, Some("Later"), DueChange::Keep, Some(false)),
        )
        .unwrap();
    let bytes = fs::read(scratch.path("todo.ics")).unwrap();
    assert_eq!(
        scratch.call("../add", add("Original", None)).unwrap(),
        initial
    );
    assert_eq!(scratch.call("edit", edit()).unwrap(), changed);
    assert_eq!(scratch.call("tick", tick(&task.uid)).unwrap(), ticked);
    assert_eq!(fs::read(scratch.path("todo.ics")).unwrap(), bytes);
    assert_eq!(scratch.list(Request::All).len(), 1);
}

#[test]
fn recovers_before_and_after_publishing() {
    for published in [false, true] {
        let mut scratch = Scratch::new();
        let reply = scratch.call("new", add("Saved", None)).unwrap();
        let target = scratch.path("todo.ics");
        let stage = scratch.path(".todo.ics.tmp-crash");
        if !published {
            fs::rename(&target, &stage).unwrap();
            age(&stage, 3_601);
        }
        let key = jobs::key("new");
        fs::remove_file(scratch.path("jobs").join(&key)).unwrap();
        let pending = jobs::Pending {
            target,
            stage,
            key,
            reply,
            identity: None,
        };
        fs::write(
            scratch.path("jobs/.pending"),
            serde_json::to_vec(&pending).unwrap(),
        )
        .unwrap();
        assert_eq!(
            scratch.call("new", add("Saved", None)).unwrap(),
            pending.reply
        );
        assert!(!scratch.path("jobs/.pending").exists());
        assert_eq!(scratch.list(Request::All).len(), 1);
    }
}

#[test]
fn refuses_to_replace_a_calendar_changed_after_it_was_read() {
    let mut scratch = Scratch::new();
    let target = scratch.path("todo.ics");
    fs::write(
        &target,
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    let jobs = scratch.path("jobs");
    fs::create_dir(&jobs).unwrap();
    fs::write(jobs.join(".pending"), b"pending").unwrap();
    let stage = scratch.path(".todo.ics.tmp-edit");
    fs::write(&stage, b"staged").unwrap();
    let pending = jobs::Pending {
        key: jobs::key("edit"),
        target: target.clone(),
        stage: stage.clone(),
        reply: Response::Tasks {
            tasks: Vec::new(),
            unreadable: Vec::new(),
        },
        identity: Some(jobs::Identity::at(&target).unwrap()),
    };

    let editor = "X-EDITOR:kept\r\n";
    let mut file = fs::File::options()
        .write(true)
        .truncate(true)
        .open(&target)
        .unwrap();
    file.write_all(editor.as_bytes()).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000))
        .unwrap();
    file.sync_all().unwrap();
    drop(file);

    assert!(matches!(
        pending.finish(&jobs, &mut scratch.0, false),
        Err(Error::Conflict(_))
    ));
    assert_eq!(fs::read_to_string(&target).unwrap(), editor);
    assert!(!stage.exists());
    assert!(!jobs.join(".pending").exists());
}

#[test]
fn uses_relative_and_absolute_file_settings() {
    let mut scratch = Scratch::new();
    scratch.setting("file", "custom/tasks.ics");
    scratch.seed("relative", None);
    assert!(scratch.path("custom/tasks.ics").is_file());
    let absolute = scratch.path("other/absolute.ics");
    scratch.setting("file", absolute.to_str().unwrap());
    scratch.seed("absolute", None);
    assert_eq!(scratch.list(Request::All)[0].title, "absolute");
    assert!(absolute.is_file());
}

#[test]
fn cleans_old_temp_files_and_prunes_replies_by_age() {
    let mut scratch = Scratch::new();
    scratch.setting("file", "custom/tasks.ics");
    scratch.setting("job_memory_days", "2");
    scratch.seed("old", None);
    scratch.seed("young", None);
    let expired = scratch.path("jobs").join(jobs::key("old"));
    let retained = scratch.path("jobs").join(jobs::key("young"));
    age(&expired, 2 * 86_400 + 1);
    age(&retained, 86_400);
    for name in [
        ".todo.ics.tmp-old",
        "jobs/.job.tmp-old",
        "custom/.tasks.ics.tmp-old",
    ] {
        let path = scratch.path(name);
        fs::write(&path, "").unwrap();
        age(&path, 3_601);
    }
    let young = scratch.path("custom/.tasks.ics.tmp-young");
    let unrelated = scratch.path("custom/.unrelated.tmp-old");
    fs::write(&young, "").unwrap();
    fs::write(&unrelated, "").unwrap();
    age(&unrelated, 3_601);
    scratch.list(Request::All);
    assert!(!expired.exists());
    assert!(retained.exists() && young.exists() && unrelated.exists());
    for name in [
        ".todo.ics.tmp-old",
        "jobs/.job.tmp-old",
        "custom/.tasks.ics.tmp-old",
    ] {
        assert!(!scratch.path(name).exists());
    }
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|line| line.level == Level::Info
                && line.message.starts_with("Removed old temp file"))
            .count(),
        3
    );
}

#[test]
fn reports_bad_tasks_and_keeps_other_calendar_properties() {
    let mut scratch = Scratch::new();
    let source = concat!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n",
        "BEGIN:VTODO\r\nSUMMARY:Missing UID\r\nEND:VTODO\r\n",
        "BEGIN:VTODO\r\nUID:ok\r\nSUMMARY:Folded\r\n  title\r\n",
        "DUE;VALUE=DATE:19700102\r\nDESCRIPTION:keep\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
    );
    let file = scratch.path("todo.ics");
    fs::write(&file, source).unwrap();
    let Response::Tasks { tasks, unreadable } = scratch.call("read", Request::All).unwrap() else {
        panic!("expected a task list");
    };
    assert_eq!(unreadable.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Yellow);
    assert_eq!(tasks[0].title, "Folded title");
    assert_eq!(tasks[0].due_ms, Some(86_400_000));
    scratch.call("tick", tick("ok")).unwrap();
    let current = fs::read_to_string(file).unwrap();
    assert!(current.contains("DESCRIPTION:keep\r\n"));
    assert!(current.contains("DUE;VALUE=DATE:19700102\r\n"));
    assert!(current.contains("SUMMARY:Missing UID\r\n"));
}

#[test]
fn rejects_invalid_settings() {
    let mut scratch = Scratch::new();
    for value in ["", " ", "x\0.ics", "jobs/z.ics", "dir/", ".x.tmp-old"] {
        scratch.setting("file", value);
        assert!(matches!(
            scratch.call("read", Request::All),
            Err(Error::InvalidSetting { name: "file", .. })
        ));
    }
    scratch.setting("file", "todo.ics");
    for value in ["-1", "x", "18446744073709551615"] {
        scratch.setting("job_memory_days", value);
        assert!(matches!(
            scratch.call("read", Request::All),
            Err(Error::InvalidSetting {
                name: "job_memory_days",
                ..
            })
        ));
    }
}

#[test]
fn rejects_invalid_requests_and_missing_tasks() {
    let mut scratch = Scratch::new();
    assert!(matches!(
        scratch.call("add", add(" ", None)),
        Err(Error::InvalidTitle)
    ));
    assert!(matches!(
        scratch.call("add", add("valid", Some(i64::MAX))),
        Err(Error::InvalidDue(_))
    ));
    assert!(matches!(
        scratch.call("tick", tick("missing")),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        scratch.call("edit", change("missing", Some("\0"), DueChange::Keep, None)),
        Err(Error::InvalidTitle)
    ));
    assert!(!scratch.path("todo.ics").exists());
}

#[test]
fn returns_file_and_record_errors_without_overwriting_inputs() {
    let mut scratch = Scratch::new();
    let file = scratch.path("todo.ics");
    fs::write(&file, "invalid calendar").unwrap();
    assert!(matches!(
        scratch.call("add", add("Task", None)),
        Err(Error::InvalidCalendar)
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "invalid calendar");
    fs::write(&file, [0xff]).unwrap();
    assert!(matches!(
        scratch.call("read", Request::All),
        Err(Error::Io(_))
    ));
    fs::write(scratch.path("jobs").join(jobs::key("add")), "invalid JSON").unwrap();
    assert!(matches!(
        scratch.call("add", add("Task", None)),
        Err(Error::Record(_))
    ));
    assert_eq!(fs::read(file).unwrap(), [0xff]);
}

#[test]
fn stops_without_writing_a_task() {
    let mut scratch = Scratch::new();
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(
        scratch.call("add", add("Task", None)),
        Err(Error::Stopped)
    ));
    assert!(!scratch.path("todo.ics").exists());
}

#[test]
fn a_held_lock_does_not_block_a_stopped_job() {
    let mut scratch = Scratch::new();
    let jobs = scratch.path("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let held = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))
        .unwrap();
    held.lock().unwrap();
    scratch.0.stop_after_emits = Some(0);
    let started = std::time::Instant::now();
    assert!(matches!(
        scratch.call("add", add("Task", None)),
        Err(Error::Stopped)
    ));
    assert!(started.elapsed() < Duration::from_secs(2));
    held.unlock().unwrap();
}

#[test]
fn concurrent_retries_share_one_write_and_reply() {
    let scratch = Scratch::new();
    let mut other = TestCtx::new(scratch.0.data_dir.clone());
    let mut first = TestCtx::new(scratch.0.data_dir.clone());
    let long_id = "../".repeat(200);
    first.job_id.clone_from(&long_id);
    other.job_id = long_id;
    let left = std::thread::spawn(move || run(add("Task", None), &mut first).unwrap());
    let right = std::thread::spawn(move || run(add("Task", None), &mut other).unwrap());
    assert_eq!(left.join().unwrap(), right.join().unwrap());
    let mut scratch = scratch;
    assert_eq!(scratch.list(Request::All).len(), 1);
}

#[test]
fn retains_replies_for_seven_days_by_default() {
    let mut scratch = Scratch::new();
    scratch.seed("eight", None);
    scratch.seed("six", None);
    let old = scratch.path("jobs").join(jobs::key("eight"));
    let recent = scratch.path("jobs").join(jobs::key("six"));
    age(&old, 8 * 86_400);
    age(&recent, 6 * 86_400);
    scratch.list(Request::All);
    assert!(!old.exists());
    assert!(recent.exists());
}

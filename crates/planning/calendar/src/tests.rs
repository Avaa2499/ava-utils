use super::*;
use au_core::TestCtx;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

struct Scratch(TestCtx<Response>);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("calendar-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(TestCtx::new(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test folder: {error}"),
            }
        }
    }

    fn call(&mut self, request: Request) -> Result<Response, Error> {
        run(request, &mut self.0)
    }

    fn path(&self) -> PathBuf {
        self.0.data_dir.join("calendar.ics")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0.data_dir).unwrap();
    }
}

fn add(title: &str, start_ms: i64, end_ms: Option<i64>) -> Request {
    Request::Add {
        title: title.into(),
        start_ms,
        end_ms,
        place: None,
    }
}

fn between(from_ms: i64, to_ms: i64) -> Request {
    Request::Between { from_ms, to_ms }
}

fn calendar(events: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\n{events}END:VCALENDAR\r\n")
}

fn age(path: &Path, seconds: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn missing_calendar_has_no_events() {
    let mut scratch = Scratch::new();
    assert_eq!(
        scratch.call(between(0, 100)).unwrap(),
        Response::Events {
            events: vec![],
            skipped: vec![],
        }
    );
    assert!(!scratch.path().exists());
}

#[test]
fn adds_and_reads_folded_text() {
    let mut scratch = Scratch::new();
    let title = format!("{}; bring tea, sugar\\milk\nNext line", "é".repeat(80));
    let place = "West, floor 3";
    let Response::Added(event) = scratch
        .call(Request::Add {
            title: title.clone(),
            start_ms: -2000,
            end_ms: Some(1000),
            place: Some(place.into()),
        })
        .unwrap()
    else {
        panic!("expected added event")
    };
    assert!(event.uid.is_some());
    assert_eq!(event.title, title);
    assert_eq!(event.place.as_deref(), Some(place));
    assert_eq!(event.start_ms, -2000);
    assert_eq!(event.end_ms, 1000);
    let raw = fs::read_to_string(scratch.path()).unwrap();
    assert!(raw.contains("DTSTART:19691231T235958Z\r\n"));
    assert!(raw.split("\r\n").all(|line| line.len() <= 75));
    assert!(raw.contains("\r\n "));
    assert_eq!(
        scratch.call(between(0, 1)).unwrap(),
        Response::Events {
            events: vec![event],
            skipped: vec![],
        }
    );
    assert!(scratch.0.progress_calls > 2);
    assert_eq!(scratch.0.logs[0].level, Level::Info);
}

#[test]
fn sorts_overlap_and_handles_instant_events() {
    let mut scratch = Scratch::new();
    for (id, title, start, end) in [
        ("1", "right boundary", 4000, None),
        ("2", "second", 2000, None),
        ("3", "left boundary end", -1000, Some(0)),
        ("4", "first", -2000, Some(1000)),
        ("5", "at range start", 0, None),
    ] {
        scratch.0.job_id = id.into();
        scratch.call(add(title, start, end)).unwrap();
    }
    let Response::Events { events, skipped } = scratch.call(between(0, 4000)).unwrap() else {
        panic!("expected events")
    };
    assert!(skipped.is_empty());
    let titles: Vec<_> = events.iter().map(|event| event.title.as_str()).collect();
    assert_eq!(titles, ["first", "at range start", "second"]);
}

#[test]
fn reads_date_duration_local_and_named_zone_and_reports_bad_event() {
    let mut scratch = Scratch::new();
    let raw = calendar(concat!(
        "BEGIN:VEVENT\r\nDTSTART;VALUE=DATE:19700102\r\nSUMMARY:All day\r\nEND:VEVENT\r\n",
        "BEGIN:VEVENT\r\nDTSTART;TZID=Europe/London:19700101T010000\r\nDURATION:PT1H\r\nSUMMARY:Named zone\r\nEND:VEVENT\r\n",
        "BEGIN:VEVENT\r\nDTSTART:19700101T020000\r\nSUMMARY:Floating\r\nEND:VEVENT\r\n",
        "BEGIN:VEVENT\r\nDTSTART:19701301T000000Z\r\nEND:VEVENT\r\n",
    ));
    fs::write(scratch.path(), raw).unwrap();
    let Response::Events { events, skipped } = scratch.call(between(0, 90_000_000)).unwrap() else {
        panic!("expected events")
    };
    assert_eq!(events.len(), 3);
    assert_eq!((events[0].start_ms, events[0].end_ms), (0, 3_600_000));
    assert_eq!(events[1].start_ms, 7_200_000);
    assert_eq!(
        (events[2].start_ms, events[2].end_ms),
        (86_400_000, 172_800_000)
    );
    assert_eq!(skipped.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Yellow);
}

#[test]
fn append_preserves_original_bytes_and_reads_fresh() {
    let mut scratch = Scratch::new();
    let original = "\u{feff}begin:vcalendar\nVERSION:2.0\nPRODID:-//test//EN\nX-TEST:long\n  value\nBEGIN:VTODO\nSUMMARY:keep this\nEND:VTODO\n";
    fs::write(scratch.path(), format!("{original}end:vcalendar")).unwrap();
    scratch.call(add("new event", 0, None)).unwrap();
    let result = fs::read_to_string(scratch.path()).unwrap();
    assert!(result.starts_with(original));
    assert!(result.ends_with("end:vcalendar"));
    fs::write(scratch.path(), calendar("")).unwrap();
    assert_eq!(
        scratch.call(between(0, 9999)).unwrap(),
        Response::Events {
            events: vec![],
            skipped: vec![],
        }
    );
}

#[test]
fn retries_add_after_external_edit_with_same_reply() {
    let mut scratch = Scratch::new();
    scratch.0.job_id = "../test".into();
    let first = scratch.call(add("first event", 0, None)).unwrap();
    let replacement = calendar("X-EXTERNAL:edited\r\n");
    fs::write(scratch.path(), &replacement).unwrap();
    assert_eq!(
        scratch.call(add("different event", 1000, None)).unwrap(),
        first
    );
    assert_eq!(fs::read_to_string(scratch.path()).unwrap(), replacement);
    assert_eq!(scratch.0.logs.len(), 1);
}

#[test]
fn recovers_on_both_sides_of_calendar_rename() {
    let mut scratch = Scratch::new();
    let target = scratch.path();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir(&jobs).unwrap();
    for (id, already_renamed) in [("job-1", false), ("job-2", true)] {
        let key: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
        let body = ical::encode(id, 0, None, None).unwrap();
        let reply = ical::decode(&body).unwrap();
        let staged = target.with_file_name(format!(
            ".calendar.ics.tmp-{}",
            reply.uid.as_deref().unwrap()
        ));
        fs::write(
            jobs.join(".pending"),
            format!("job-{key}\0{}\0{body}", target.display()),
        )
        .unwrap();
        fs::write(&staged, calendar(&body)).unwrap();
        if already_renamed {
            fs::rename(&staged, &target).unwrap();
            fs::write(&target, calendar("X-CHANGED:yes\r\n")).unwrap();
        } else {
            age(&staged, 3601);
        }
        scratch.0.job_id = id.into();
        assert_eq!(
            scratch.call(add("ignored", 0, None)).unwrap(),
            Response::Added(reply)
        );
        let contents = fs::read_to_string(&target).unwrap();
        if already_renamed {
            assert!(contents.contains("X-CHANGED:yes"));
            assert!(!contents.contains("BEGIN:VEVENT"));
        } else {
            assert_eq!(contents.matches("BEGIN:VEVENT").count(), 1);
        }
        assert!(!staged.exists());
        assert!(!jobs.join(".pending").exists());
    }
}

#[test]
fn refuses_to_replace_a_calendar_changed_after_it_was_read() {
    let mut scratch = Scratch::new();
    let target = scratch.path();
    fs::write(&target, calendar("")).unwrap();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir(&jobs).unwrap();
    let body = ical::encode("event", 0, None, None).unwrap();
    let identity = jobs::Identity::at(&target).unwrap();
    let data = format!(
        "job-00\0{}\0{}\0{body}",
        target.display(),
        identity.encode()
    );
    fs::write(jobs.join(".pending"), &data).unwrap();
    let record = jobs::Record::parse(&data, &jobs).unwrap();
    let staged = record.stage_path().unwrap();
    fs::write(&staged, calendar(&body)).unwrap();

    let editor = calendar("X-EDITOR:kept\r\n");
    let mut file = File::options()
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
        record.finish(&jobs, &mut scratch.0, false),
        Err(Error::Conflict(_))
    ));
    assert_eq!(fs::read_to_string(&target).unwrap(), editor);
    assert!(!staged.exists());
    assert!(!jobs.join(".pending").exists());
}

#[test]
fn prunes_only_old_temps_and_expired_replies() {
    let mut scratch = Scratch::new();
    scratch
        .0
        .settings
        .insert("job_memory_days".into(), "2".into());
    scratch
        .0
        .settings
        .insert("file".into(), "sub/custom.ics".into());
    scratch.call(add("first", 0, None)).unwrap();
    scratch.0.job_id = "job-2".into();
    scratch.call(add("second", 0, None)).unwrap();
    let data = &scratch.0.data_dir;
    assert!(data.join("sub/custom.ics").is_file());
    let old_reply = data.join("jobs/job-6a6f622d31");
    let young_reply = data.join("jobs/job-6a6f622d32");
    age(&old_reply, 2 * 86_400 + 10);
    age(&young_reply, 86_400);
    let temps = [
        data.join("sub/.custom.ics.tmp-old"),
        data.join("jobs/..pending.tmp-old"),
        data.join(".other.tmp-old"),
        data.join("sub/.custom.ics.tmp-young"),
    ];
    for (i, path) in temps.iter().enumerate() {
        fs::write(path, "").unwrap();
        if i < 3 {
            age(path, 3601);
        }
    }
    scratch.call(between(0, 1000)).unwrap();
    assert!(!old_reply.exists());
    assert!(young_reply.exists());
    assert!(temps[..3].iter().all(|path| !path.exists()));
    assert!(temps[3].exists());
    assert_eq!(
        scratch
            .0
            .logs
            .iter()
            .filter(|log| log.message.starts_with("Removed old temp"))
            .count(),
        3
    );
}

#[test]
fn accepts_absolute_file_setting() {
    let mut scratch = Scratch::new();
    let path = scratch.0.data_dir.join("elsewhere/absolute.ics");
    scratch
        .0
        .settings
        .insert("file".into(), path.to_str().unwrap().into());
    scratch.call(add("absolute", 0, None)).unwrap();
    assert!(path.is_file());
    assert!(!scratch.path().exists());
}

#[test]
fn returns_errors_for_invalid_settings() {
    let mut scratch = Scratch::new();
    for value in ["", "../escape.ics", "jobs/.lock", "bad\0name"] {
        scratch.0.settings.insert("file".into(), value.into());
        assert!(matches!(
            scratch.call(between(0, 1000)),
            Err(Error::InvalidSetting { name: "file", .. })
        ));
    }
    scratch.0.settings.clear();
    for value in ["-1", "abc", "18446744073709551615"] {
        scratch
            .0
            .settings
            .insert("job_memory_days".into(), value.into());
        assert!(matches!(
            scratch.call(between(0, 1000)),
            Err(Error::InvalidSetting {
                name: "job_memory_days",
                ..
            })
        ));
    }
}

#[test]
fn returns_errors_for_invalid_requests() {
    let mut scratch = Scratch::new();
    assert!(matches!(
        scratch.call(between(1, 1)),
        Err(Error::InvalidRange)
    ));
    for request in [
        add(" ", 0, None),
        add("bad\0title", 0, None),
        add("bad end", 1000, Some(0)),
        add("fraction", 1, None),
        add("out of bounds", i64::MAX, None),
    ] {
        assert!(matches!(scratch.call(request), Err(Error::InvalidEvent(_))));
    }
    assert!(!scratch.path().exists());
}

#[test]
fn reports_an_unreadable_file_and_preserves_it() {
    let mut scratch = Scratch::new();
    fs::write(scratch.path(), [0xff]).unwrap();
    let Response::Events { events, skipped } = scratch.call(between(0, 1000)).unwrap() else {
        panic!("expected events")
    };
    assert!(events.is_empty());
    assert_eq!(skipped.len(), 1);
    assert_eq!(scratch.0.logs[0].level, Level::Yellow);
    assert!(matches!(
        scratch.call(add("event", 0, None)),
        Err(Error::Io(_))
    ));
    assert_eq!(fs::read(scratch.path()).unwrap(), [0xff]);
}

#[test]
fn refuses_to_overwrite_invalid_calendar() {
    let mut scratch = Scratch::new();
    fs::write(scratch.path(), "BEGIN:VCALENDAR\n").unwrap();
    assert!(matches!(
        scratch.call(add("event", 0, None)),
        Err(Error::InvalidCalendar)
    ));
    assert_eq!(
        fs::read_to_string(scratch.path()).unwrap(),
        "BEGIN:VCALENDAR\n"
    );
}

#[test]
fn returns_error_for_a_broken_job_record() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
    fs::create_dir(&jobs).unwrap();
    fs::write(jobs.join(".pending"), "broken").unwrap();
    assert!(matches!(
        scratch.call(between(0, 1000)),
        Err(Error::InvalidJobRecord)
    ));
}

#[test]
fn stops_before_adding_event() {
    let mut scratch = Scratch::new();
    scratch.0.stop_after_emits = Some(0);
    assert!(matches!(
        scratch.call(add("event", 0, None)),
        Err(Error::Stopped)
    ));
    assert!(!scratch.path().exists());
}

#[test]
fn a_held_lock_does_not_block_a_stopped_job() {
    let mut scratch = Scratch::new();
    let jobs = scratch.0.data_dir.join("jobs");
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
        scratch.call(add("event", 0, None)),
        Err(Error::Stopped)
    ));
    assert!(started.elapsed() < Duration::from_secs(2));
    held.unlock().unwrap();
}

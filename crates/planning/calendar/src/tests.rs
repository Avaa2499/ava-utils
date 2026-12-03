use super::*;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "calendar-test-{tag}-{}-{}",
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

fn at(y: i32, m: u8, day: u8, h: u8, min: u8) -> Moment {
    Moment::at(d(y, m, day), Time::new(h, min, 0).unwrap(), Zone::Utc)
}

const SAMPLE: &str = "BEGIN:VCALENDAR\r
VERSION:2.0\r
PRODID:-//test//EN\r
BEGIN:VEVENT\r
UID:a\r
DTSTART:20261203T090000Z\r
DTEND:20261203T100000Z\r
SUMMARY:Standup\\, team\r
LOCATION:Room 1\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:b\r
DTSTART;VALUE=DATE:20261205\r
SUMMARY:Holiday\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:broken\r
DTSTART:not-a-date\r
SUMMARY:Bad\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:c\r
DTSTART;TZID=Europe/Paris:20261210T140000\r
DURATION:PT2H\r
RRULE:FREQ=WEEKLY\r
SUMMARY:Long title that is folded over\r
  two lines\r
END:VEVENT\r
END:VCALENDAR\r
";

#[test]
fn reads_all_events_and_reports_broken_one() {
    let t = TempDir::new("read");
    let p = t.file("cal.ics", SAMPLE);
    let (events, problems) = read_events(&p).unwrap();
    let titles: Vec<_> = events.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Standup, team",
            "Holiday",
            "Long title that is folded over two lines"
        ]
    );
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].line, 16);
    assert_eq!(events[0].place.as_deref(), Some("Room 1"));
    assert_eq!(events[1].end, Moment::date(d(2026, 12, 6)));
    assert_eq!(
        events[2].end,
        Moment::at(
            d(2026, 12, 10),
            Time::new(16, 0, 0).unwrap(),
            Zone::Tzid("Europe/Paris".into())
        )
    );
    assert!(events[2].repeats);
}

#[test]
fn missing_file_is_empty_calendar() {
    let t = TempDir::new("missing");
    let (e, p) = read_events(&t.0.join("none.ics")).unwrap();
    assert!(e.is_empty() && p.is_empty());
}

#[test]
fn between_filters_by_overlap() {
    let t = TempDir::new("between");
    let p = t.file("cal.ics", SAMPLE);
    let titles = |from, to| -> Vec<String> {
        between(&p, &from, &to)
            .unwrap()
            .0
            .into_iter()
            .map(|e| e.title)
            .collect()
    };
    assert_eq!(
        titles(at(2026, 12, 3, 9, 30), at(2026, 12, 3, 9, 45)),
        ["Standup, team"]
    );
    assert!(titles(at(2026, 12, 3, 10, 0), at(2026, 12, 4, 0, 0)).is_empty());
    assert_eq!(
        titles(Moment::date(d(2026, 12, 5)), Moment::date(d(2026, 12, 6))),
        ["Holiday"]
    );
    assert_eq!(
        titles(Moment::date(d(2026, 12, 1)), Moment::date(d(2027, 1, 1))).len(),
        3
    );
    assert!(matches!(
        between(&p, &at(2026, 12, 2, 0, 0), &at(2026, 12, 1, 0, 0)),
        Err(Error::BadInput(_))
    ));
}

#[test]
fn zero_length_event_counts_when_it_starts_in_range() {
    let t = TempDir::new("instant");
    let p = t.file(
        "cal.ics",
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261203T120000\nSUMMARY:Ping\nEND:VEVENT\nEND:VCALENDAR\n",
    );
    let from = Moment::at(d(2026, 12, 3), Time::new(12, 0, 0).unwrap(), Zone::Floating);
    let to = from.plus_seconds(60);
    assert_eq!(between(&p, &from, &to).unwrap().0.len(), 1);
    assert!(between(&p, &to, &to.plus_seconds(60)).unwrap().0.is_empty());
}

fn new_event(title: &str, start: Moment, end: Option<Moment>) -> NewEvent {
    NewEvent {
        title: title.into(),
        start,
        end,
        place: Some("Cafe; corner".into()),
    }
}

#[test]
fn add_creates_calendar_and_reads_back() {
    let t = TempDir::new("addnew");
    let p = t.0.join("cal.ics");
    let added = add_event(
        &p,
        new_event(
            "Lunch, with Sam",
            at(2026, 12, 4, 12, 0),
            Some(at(2026, 12, 4, 13, 0)),
        ),
    )
    .unwrap();
    assert!(added.uid.is_some());
    let (events, problems) = read_events(&p).unwrap();
    assert!(problems.is_empty());
    assert_eq!(events, vec![added]);
    assert_eq!(events[0].place.as_deref(), Some("Cafe; corner"));
}

#[test]
fn add_keeps_every_other_byte() {
    let t = TempDir::new("addkeep");
    let p = t.file("cal.ics", SAMPLE);
    add_event(
        &p,
        new_event("Dentist", Moment::date(d(2026, 12, 20)), None),
    )
    .unwrap();
    let after = fs::read_to_string(&p).unwrap();
    let cut = SAMPLE.rfind("END:VCALENDAR").unwrap();
    assert!(after.starts_with(&SAMPLE[..cut]));
    assert!(after.ends_with("END:VEVENT\r\nEND:VCALENDAR\r\n"));
    let (events, problems) = read_events(&p).unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(
        problems.len(),
        1,
        "the broken event is still there, still skipped"
    );
    assert_eq!(events[3].end, Moment::date(d(2026, 12, 21)));
    assert_eq!(fs::read_dir(&t.0).unwrap().count(), 1, "no temp files left");
}

#[test]
fn add_refuses_bad_input_and_unknown_files() {
    let t = TempDir::new("addbad");
    let p = t.0.join("cal.ics");
    let s = at(2026, 12, 4, 12, 0);
    let bad_zone = Moment::at(
        d(2026, 12, 4),
        Time::new(1, 0, 0).unwrap(),
        Zone::Tzid("a\"b".into()),
    );
    for bad in [
        new_event("  ", s.clone(), None),
        new_event("x", s.clone(), Some(at(2026, 12, 4, 11, 0))),
        new_event("x", s.clone(), Some(Moment::date(d(2026, 12, 5)))),
        new_event("x", bad_zone, None),
    ] {
        assert!(matches!(add_event(&p, bad), Err(Error::BadInput(_))));
    }
    assert!(!p.exists());
    let junk = t.file("junk.ics", "hello, not a calendar\n");
    assert!(matches!(
        add_event(&junk, new_event("x", s, None)),
        Err(Error::NotACalendar { .. })
    ));
    assert_eq!(
        fs::read_to_string(&junk).unwrap(),
        "hello, not a calendar\n"
    );
}

#[test]
fn run_dispatches() {
    let t = TempDir::new("run");
    let p = t.0.join("cal.ics");
    let r = run(&p, Request::Add(new_event("A", at(2026, 1, 1, 8, 0), None))).unwrap();
    assert!(matches!(r, Response::Added(_)));
    let r = run(
        &p,
        Request::Between {
            from: Moment::date(d(2026, 1, 1)),
            to: Moment::date(d(2026, 1, 2)),
        },
    )
    .unwrap();
    let Response::Events { events, .. } = r else {
        panic!("wrong response")
    };
    assert_eq!(events.len(), 1);
}

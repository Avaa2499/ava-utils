use super::*;
use au_core::TestCtx;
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
    /// Writes the default calendar file.
    fn calendar(&self, content: &str) -> PathBuf {
        self.file(DEFAULT_FILE, content)
    }
    fn file(&self, name: &str, content: &str) -> PathBuf {
        let p = self.0.join(name);
        fs::write(&p, content).unwrap();
        p
    }
    fn ctx(&self) -> TestCtx<Response> {
        TestCtx::new(&self.0)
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

fn all() -> Request {
    Request::Between {
        from: Moment::date(d(0, 1, 1)),
        to: Moment::date(d(9999, 12, 31)),
    }
}

fn events(ctx: &mut TestCtx<Response>, req: Request) -> (Vec<Event>, Vec<Problem>) {
    match run(req, ctx).unwrap() {
        Response::Events { events, problems } => (events, problems),
        other => panic!("wrong response {other:?}"),
    }
}

fn titles(ctx: &mut TestCtx<Response>, from: Moment, to: Moment) -> Vec<String> {
    events(ctx, Request::Between { from, to })
        .0
        .into_iter()
        .map(|e| e.title)
        .collect()
}

fn add(ctx: &mut TestCtx<Response>, new: NewEvent) -> Result<Event, Error> {
    run(Request::Add(new), ctx).map(|r| match r {
        Response::Added(e) => e,
        other => panic!("wrong response {other:?}"),
    })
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
    t.calendar(SAMPLE);
    let mut ctx = t.ctx();
    let (events, problems) = events(&mut ctx, all());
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
    assert_eq!(ctx.progress_calls, 4, "one progress per event read");
    assert_eq!(ctx.logs.len(), 1);
    assert!(ctx.logs[0].message.contains("line 16"));
}

#[test]
fn missing_file_is_empty_calendar() {
    let t = TempDir::new("missing");
    let (e, p) = events(&mut t.ctx(), all());
    assert!(e.is_empty() && p.is_empty());
}

#[test]
fn file_setting_relative_and_absolute() {
    let t = TempDir::new("setting");
    t.file("mine.ics", SAMPLE);
    let mut ctx = t.ctx().with_setting("file", "mine.ics");
    assert_eq!(events(&mut ctx, all()).0.len(), 3);

    let other = TempDir::new("setting-abs");
    let abs = other.file("abs.ics", SAMPLE);
    let mut ctx = t.ctx().with_setting("file", abs.to_str().unwrap());
    assert_eq!(events(&mut ctx, all()).0.len(), 3);
    add(&mut ctx, new_event("Abs", at(2026, 1, 1, 8, 0), None)).unwrap();
    assert_eq!(events(&mut ctx, all()).0.len(), 4);
    assert!(!t.0.join(DEFAULT_FILE).exists());
}

#[test]
fn between_filters_by_overlap() {
    let t = TempDir::new("between");
    t.calendar(SAMPLE);
    let mut ctx = t.ctx();
    assert_eq!(
        titles(&mut ctx, at(2026, 12, 3, 9, 30), at(2026, 12, 3, 9, 45)),
        ["Standup, team"]
    );
    assert!(titles(&mut ctx, at(2026, 12, 3, 10, 0), at(2026, 12, 4, 0, 0)).is_empty());
    assert_eq!(
        titles(
            &mut ctx,
            Moment::date(d(2026, 12, 5)),
            Moment::date(d(2026, 12, 6))
        ),
        ["Holiday"]
    );
    assert_eq!(
        titles(
            &mut ctx,
            Moment::date(d(2026, 12, 1)),
            Moment::date(d(2027, 1, 1))
        )
        .len(),
        3
    );
    let backwards = Request::Between {
        from: at(2026, 12, 2, 0, 0),
        to: at(2026, 12, 1, 0, 0),
    };
    assert!(matches!(run(backwards, &mut ctx), Err(Error::BadInput(_))));
}

#[test]
fn zero_length_event_counts_when_it_starts_in_range() {
    let t = TempDir::new("instant");
    t.calendar(
        "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261203T120000\nSUMMARY:Ping\nEND:VEVENT\nEND:VCALENDAR\n",
    );
    let mut ctx = t.ctx();
    let from = Moment::at(d(2026, 12, 3), Time::new(12, 0, 0).unwrap(), Zone::Floating);
    let to = from.plus_seconds(60).unwrap();
    assert_eq!(titles(&mut ctx, from, to.clone()), ["Ping"]);
    let later = to.plus_seconds(60).unwrap();
    assert!(titles(&mut ctx, to, later).is_empty());
}

#[test]
fn bad_and_out_of_range_durations_are_problems_not_panics() {
    let t = TempDir::new("durations");
    // cards::parse_duration is stricter than the old copy: units must come in order.
    t.calendar(
        "BEGIN:VCALENDAR\r
BEGIN:VEVENT\r
DTSTART:20261203T120000\r
DURATION:PT1M1H\r
SUMMARY:Out of order\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART:20261203T120000\r
DURATION:PT9223372036854775807S\r
SUMMARY:Huge\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART;VALUE=DATE:99991231\r
SUMMARY:Last day\r
END:VEVENT\r
BEGIN:VEVENT\r
DTSTART:20261203T120000\r
DURATION:P1DT1H\r
SUMMARY:Fine\r
END:VEVENT\r
END:VCALENDAR\r
",
    );
    let (events, problems) = events(&mut t.ctx(), all());
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].end,
        Moment::at(d(2026, 12, 4), Time::new(13, 0, 0).unwrap(), Zone::Floating)
    );
    let lines: Vec<_> = problems.iter().map(|p| p.line).collect();
    assert_eq!(lines, [2, 7, 12]);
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
    let mut ctx = t.ctx();
    let added = add(
        &mut ctx,
        new_event(
            "Lunch, with Sam",
            at(2026, 12, 4, 12, 0),
            Some(at(2026, 12, 4, 13, 0)),
        ),
    )
    .unwrap();
    assert!(added.uid.is_some());
    assert!(t.0.join(DEFAULT_FILE).is_file());
    let (events, problems) = events(&mut ctx, all());
    assert!(problems.is_empty());
    assert_eq!(events, vec![added]);
    assert_eq!(events[0].place.as_deref(), Some("Cafe; corner"));
    assert!(ctx.logs.iter().any(|l| l.message.contains("new calendar")));
}

#[test]
fn add_keeps_every_other_byte() {
    let t = TempDir::new("addkeep");
    let p = t.calendar(SAMPLE);
    let mut ctx = t.ctx();
    add(
        &mut ctx,
        new_event("Dentist", Moment::date(d(2026, 12, 20)), None),
    )
    .unwrap();
    let after = fs::read_to_string(&p).unwrap();
    let cut = SAMPLE.rfind("END:VCALENDAR").unwrap();
    assert!(after.starts_with(&SAMPLE[..cut]));
    assert!(after.ends_with("END:VEVENT\r\nEND:VCALENDAR\r\n"));
    let (events, problems) = events(&mut ctx, all());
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
    let mut ctx = t.ctx();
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
        new_event("x", Moment::date(d(9999, 12, 31)), None),
    ] {
        assert!(matches!(add(&mut ctx, bad), Err(Error::BadInput(_))));
    }
    assert!(!t.0.join(DEFAULT_FILE).exists());
    let junk = t.file("junk.ics", "hello, not a calendar\n");
    let mut ctx = t.ctx().with_setting("file", "junk.ics");
    assert!(matches!(
        add(&mut ctx, new_event("x", s, None)),
        Err(Error::NotACalendar { .. })
    ));
    assert_eq!(
        fs::read_to_string(&junk).unwrap(),
        "hello, not a calendar\n"
    );
}

#[test]
fn unreadable_file_is_an_error_not_a_panic() {
    let t = TempDir::new("notutf8");
    fs::write(t.0.join(DEFAULT_FILE), [0xff, 0xfe, b'\n']).unwrap();
    let err = run(all(), &mut t.ctx()).unwrap_err();
    assert!(matches!(err, Error::Io { .. }));
    assert!(err.to_string().contains("not UTF-8"));
}

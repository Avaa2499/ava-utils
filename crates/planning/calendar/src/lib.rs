//! Reads calendar events, or adds one. See README.md for the rules.
//!
//! The calendar is one local iCalendar (`.ics`) file, set by the `file` setting (relative to
//! the data folder unless absolute). Adding an event inserts it; every other byte of the file
//! is kept as it was. The shared line format comes from `cards`.

pub mod ical;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use au_core::{Ctx, Level};
pub use cards::Problem;
pub use ical::{Date, Moment, Time, Zone};

const DEFAULT_FILE: &str = "calendar.ics";
const DAY: i64 = 86_400;

/// One event as read from the calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The event's UID, if the file has one.
    pub uid: Option<String>,
    pub title: String,
    pub start: Moment,
    /// From DTEND, or DTSTART + DURATION; otherwise the next day for all-day events,
    /// or the start itself for timed ones.
    pub end: Moment,
    pub place: Option<String>,
    /// True if it has a repeat rule. Only the first occurrence is shown.
    pub repeats: bool,
}

/// A new event to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEvent {
    pub title: String,
    pub start: Moment,
    pub end: Option<Moment>,
    pub place: Option<String>,
}

/// What the crate is asked to do. One variant per command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Events that overlap `[from, to)`.
    Between { from: Moment, to: Moment },
    /// Add one event.
    Add(NewEvent),
}

/// What the crate gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// Events sorted by start. `problems` lists entries that could not be read; they are skipped.
    Events {
        events: Vec<Event>,
        problems: Vec<Problem>,
    },
    Added(Event),
}

/// Everything that can go wrong.
#[derive(Debug)]
pub enum Error {
    /// The request itself is not usable (empty title, end before start, ...).
    BadInput(String),
    /// The file has content but no `END:VCALENDAR`, so there is no safe place to add to.
    NotACalendar {
        path: PathBuf,
    },
    Io {
        path: PathBuf,
        source: io::Error,
    },
    /// The system clock is outside years 1970 to 9999, so no DTSTAMP can be written.
    Clock,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadInput(why) => write!(f, "bad input: {why}"),
            Error::NotACalendar { path } => {
                write!(
                    f,
                    "{}: not an iCalendar file (no END:VCALENDAR)",
                    path.display()
                )
            }
            Error::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Error::Clock => write!(f, "system clock is outside years 1970 to 9999"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Runs one request against the calendar file.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let path = calendar_path(ctx);
    match request {
        Request::Between { from, to } => {
            let (events, problems) = between(&path, &from, &to, ctx)?;
            Ok(Response::Events { events, problems })
        }
        Request::Add(new) => add_event(&path, new, ctx).map(Response::Added),
    }
}

/// The `file` setting, relative to the data folder unless absolute.
fn calendar_path(ctx: &dyn Ctx<Response>) -> PathBuf {
    let file = ctx
        .setting("file")
        .unwrap_or_else(|| DEFAULT_FILE.to_string());
    let file = Path::new(&file);
    if file.is_absolute() {
        file.to_path_buf()
    } else {
        ctx.data_dir().join(file)
    }
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Reads the calendar file. A missing file is an empty calendar.
fn read_text(path: &Path) -> Result<String, Error> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| Error::Io {
            path: path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidData, "file is not UTF-8"),
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(io_err(path)(e)),
    }
}

/// The end an event has when it gives none: the next day for all-day events,
/// the start itself for timed ones.
fn default_end(start: &Moment) -> Option<Moment> {
    if start.time.is_none() {
        start.plus_seconds(DAY)
    } else {
        Some(start.clone())
    }
}

/// Turns one VEVENT into an Event, or says why it cannot.
fn to_event(c: &cards::Component) -> Result<Event, String> {
    let start_line = c.get("DTSTART").ok_or("event has no DTSTART")?;
    let start = Moment::from_line(start_line)?;
    let end = if let Some(l) = c.get("DTEND") {
        Moment::from_line(l)?
    } else if let Some(l) = c.get("DURATION") {
        let secs = cards::parse_duration(&l.value).ok_or("bad DURATION")?;
        start
            .plus_seconds(secs)
            .ok_or("DURATION ends outside years 0 to 9999")?
    } else {
        default_end(&start).ok_or("event ends after year 9999")?
    };
    let text = |name| c.get(name).map(|l| cards::unescape(&l.value));
    Ok(Event {
        uid: text("UID"),
        title: text("SUMMARY").unwrap_or_default(),
        start,
        end,
        place: text("LOCATION").filter(|p| !p.is_empty()),
        repeats: c.get("RRULE").is_some() || c.get("RDATE").is_some(),
    })
}

/// Every event in the file, sorted by start, plus the entries that could not be read.
fn read_events(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(Vec<Event>, Vec<Problem>), Error> {
    let text = read_text(path)?;
    let lines = cards::unfold(&text);
    let (comps, mut problems) = cards::components(&lines, "VEVENT");
    let mut events = Vec::new();
    for c in &comps {
        match to_event(c) {
            Ok(e) => events.push(e),
            Err(reason) => problems.push(Problem {
                line: lines[c.begin].line_no,
                reason,
            }),
        }
        ctx.progress();
    }
    events.sort_by_key(|e| e.start.wall_seconds());
    problems.sort_by_key(|p| p.line);
    for p in &problems {
        ctx.log(
            Level::Info,
            &format!("{}: skipped unreadable entry at {p}", path.display()),
        );
    }
    Ok((events, problems))
}

/// Events that overlap `[from, to)`. An event with no length counts if it starts in the range.
/// Times are compared as written: time zones are not converted.
fn between(
    path: &Path,
    from: &Moment,
    to: &Moment,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(Vec<Event>, Vec<Problem>), Error> {
    if to.wall_seconds() < from.wall_seconds() {
        return Err(Error::BadInput("range ends before it starts".into()));
    }
    let (events, problems) = read_events(path, ctx)?;
    let (f, t) = (from.wall_seconds(), to.wall_seconds());
    let events = events
        .into_iter()
        .filter(|e| {
            let (s, en) = (e.start.wall_seconds(), e.end.wall_seconds());
            s < t && (en > f || (en <= s && s >= f))
        })
        .collect();
    Ok((events, problems))
}

/// Adds one event. The new event goes just before the file's last `END:VCALENDAR`;
/// everything else in the file is kept byte for byte. A missing or empty file becomes
/// a new calendar. The write is crash-safe.
fn add_event(path: &Path, new: NewEvent, ctx: &mut dyn Ctx<Response>) -> Result<Event, Error> {
    let title = new.title.trim();
    if title.is_empty() {
        return Err(Error::BadInput("event has no title".into()));
    }
    new.start.check().map_err(Error::BadInput)?;
    let end = match &new.end {
        Some(end) => {
            end.check().map_err(Error::BadInput)?;
            if end.time.is_some() != new.start.time.is_some() {
                return Err(Error::BadInput(
                    "start and end must both be dates or both be times".into(),
                ));
            }
            if end.wall_seconds() < new.start.wall_seconds() {
                return Err(Error::BadInput("event ends before it starts".into()));
            }
            end.clone()
        }
        None => default_end(&new.start)
            .ok_or_else(|| Error::BadInput("event ends after year 9999".into()))?,
    };
    let place = new
        .place
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let stamp = Moment::now_utc().ok_or(Error::Clock)?;

    let mut text = read_text(path)?;
    let new_file = text.trim().is_empty();
    if new_file {
        text = ical::empty_calendar();
    }
    let lines = cards::unfold(&text);
    let Some(insert_at) = ical::calendar_end(&lines) else {
        return Err(Error::NotACalendar {
            path: path.to_path_buf(),
        });
    };

    let uid = cards::new_uid();
    let mut block = String::new();
    block.push_str(&cards::fold("BEGIN:VEVENT"));
    block.push_str(&cards::fold(&format!("UID:{}", cards::escape(&uid))));
    block.push_str(&cards::fold(&stamp.to_line("DTSTAMP")));
    block.push_str(&cards::fold(&new.start.to_line("DTSTART")));
    if let Some(end) = &new.end {
        block.push_str(&cards::fold(&end.to_line("DTEND")));
    }
    block.push_str(&cards::fold(&format!("SUMMARY:{}", cards::escape(title))));
    if let Some(p) = place {
        block.push_str(&cards::fold(&format!("LOCATION:{}", cards::escape(p))));
    }
    block.push_str(&cards::fold("END:VEVENT"));

    // Make sure the line before the insert point is ended.
    let mut head = text[..insert_at].to_string();
    if !head.is_empty() && !head.ends_with('\n') {
        head.push_str("\r\n");
    }
    let out = format!("{head}{block}{}", &text[insert_at..]);
    cards::write_atomic(path, out.as_bytes()).map_err(io_err(path))?;
    if new_file {
        ctx.log(
            Level::Info,
            &format!("{}: started a new calendar", path.display()),
        );
    }
    ctx.log(
        Level::Info,
        &format!("{}: added event {uid}", path.display()),
    );

    Ok(Event {
        uid: Some(uid),
        title: title.to_string(),
        start: new.start,
        end,
        place: place.map(str::to_string),
        repeats: false,
    })
}

#[cfg(test)]
mod tests;

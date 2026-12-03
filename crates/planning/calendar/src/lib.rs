//! Reads calendar events, or adds one.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! The calendar is one local iCalendar (`.ics`) file whose path the caller gives.
//! Adding an event appends it; every other byte of the file is kept as it was.

pub mod ical;

use std::fmt;
use std::io;
use std::path::PathBuf;

pub use ical::{Date, Moment, Problem, Time, Zone};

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

/// What the crate is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Events that overlap `[from, to)`.
    Between { from: Moment, to: Moment },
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
    NotACalendar { path: PathBuf },
    Io { path: PathBuf, source: io::Error },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadInput(why) => write!(f, "bad input: {why}"),
            Error::NotACalendar { path } => {
                write!(f, "{}: not an iCalendar file (no END:VCALENDAR)", path.display())
            }
            Error::Io { path, source } => write!(f, "{}: {source}", path.display()),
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

fn io_err(path: &std::path::Path) -> impl FnOnce(io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Reads the calendar file. A missing file is an empty calendar.
fn read_text(path: &std::path::Path) -> Result<String, Error> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| Error::Io {
            path: path.to_path_buf(),
            source: io::Error::new(io::ErrorKind::InvalidData, "file is not UTF-8"),
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(io_err(path)(e)),
    }
}

/// Turns one VEVENT into an Event, or says why it cannot.
fn to_event(c: &ical::Component) -> Result<Event, String> {
    let start_line = c.get("DTSTART").ok_or("event has no DTSTART")?;
    let start = Moment::from_line(start_line)?;
    let end = if let Some(l) = c.get("DTEND") {
        Moment::from_line(l)?
    } else if let Some(l) = c.get("DURATION") {
        let secs = ical::parse_duration(&l.value).ok_or("bad DURATION")?;
        start.plus_seconds(secs)
    } else if start.time.is_none() {
        start.plus_seconds(86_400)
    } else {
        start.clone()
    };
    let text = |name| c.get(name).map(|l| ical::unescape(&l.value));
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
pub fn read_events(path: &std::path::Path) -> Result<(Vec<Event>, Vec<Problem>), Error> {
    let text = read_text(path)?;
    let lines = ical::unfold(&text);
    let (comps, mut problems) = ical::components(&lines, "VEVENT");
    let mut events = Vec::new();
    for c in &comps {
        match to_event(c) {
            Ok(e) => events.push(e),
            Err(reason) => problems.push(Problem {
                line: lines[c.begin].line_no,
                reason,
            }),
        }
    }
    events.sort_by_key(|e| e.start.wall_seconds());
    problems.sort_by_key(|p| p.line);
    Ok((events, problems))
}

/// Events that overlap `[from, to)`. An event with no length counts if it starts in the range.
/// Times are compared as written: time zones are not converted.
pub fn between(
    path: &std::path::Path,
    from: &Moment,
    to: &Moment,
) -> Result<(Vec<Event>, Vec<Problem>), Error> {
    if to.wall_seconds() < from.wall_seconds() {
        return Err(Error::BadInput("range ends before it starts".into()));
    }
    let (events, problems) = read_events(path)?;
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

#[cfg(test)]
mod tests;

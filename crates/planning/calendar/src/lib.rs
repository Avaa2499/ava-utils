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

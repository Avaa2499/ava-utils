//! Keeps a list of tasks.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Tasks are iCalendar to-dos (VTODO) in one local `.ics` file whose path the caller gives.
//! Changes rewrite only the task being changed; every other byte of the file is kept.

pub mod ical;

use std::fmt;
use std::io;
use std::path::PathBuf;

pub use ical::{Date, Moment, Problem, Time, Zone};

/// One task as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// The task's UID. Tasks without one can be read but not changed.
    pub uid: Option<String>,
    pub title: String,
    pub due: Option<Moment>,
    /// Completed (or cancelled) tasks are done.
    pub done: bool,
}

/// A new task to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    pub title: String,
    pub due: Option<Moment>,
}

/// Changes to one task. `None` leaves a field as it is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TaskChange {
    pub uid: String,
    pub title: Option<String>,
    /// `Some(None)` removes the due date.
    pub due: Option<Option<Moment>>,
    pub done: Option<bool>,
}

/// What the crate is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Add(NewTask),
    Change(TaskChange),
    /// Tick a task off (same as a change with `done: Some(true)`).
    Tick { uid: String },
    /// Tasks not done whose due date is at or before `by`.
    Due { by: Moment },
    /// Every task.
    All,
}

/// What the crate gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// Tasks sorted by due date (no due date last). `problems` lists entries that could
    /// not be read; they are skipped and left untouched in the file.
    Tasks {
        tasks: Vec<Task>,
        problems: Vec<Problem>,
    },
    Added(Task),
    Changed(Task),
}

/// Everything that can go wrong.
#[derive(Debug)]
pub enum Error {
    /// The request itself is not usable (empty title, bad time zone name, ...).
    BadInput(String),
    NotFound { uid: String },
    /// The file has content but no `END:VCALENDAR`, so there is no safe place to add to.
    NotACalendar { path: PathBuf },
    Io { path: PathBuf, source: io::Error },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadInput(why) => write!(f, "bad input: {why}"),
            Error::NotFound { uid } => write!(f, "no task with UID {uid:?}"),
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

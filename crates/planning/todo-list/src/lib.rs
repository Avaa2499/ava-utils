//! Keeps a list of tasks.
//!
//! The core job only: no sockets and no message format yet. See README.md for the rules.
//!
//! Tasks are iCalendar to-dos (VTODO) in one local `.ics` file whose path the caller gives.
//! Changes rewrite only the task being changed; every other byte of the file is kept.

mod atomic;
pub mod ical;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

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
    Tick {
        uid: String,
    },
    /// Tasks not done whose due date is at or before `by`.
    Due {
        by: Moment,
    },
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
    NotFound {
        uid: String,
    },
    /// The file has content but no `END:VCALENDAR`, so there is no safe place to add to.
    NotACalendar {
        path: PathBuf,
    },
    Io {
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadInput(why) => write!(f, "bad input: {why}"),
            Error::NotFound { uid } => write!(f, "no task with UID {uid:?}"),
            Error::NotACalendar { path } => {
                write!(
                    f,
                    "{}: not an iCalendar file (no END:VCALENDAR)",
                    path.display()
                )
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

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Reads the task file. A missing file is an empty list.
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

/// Turns one VTODO into a Task, or says why it cannot.
fn to_task(c: &ical::Component) -> Result<Task, String> {
    let due = c.get("DUE").map(Moment::from_line).transpose()?;
    let text = |name| c.get(name).map(|l| ical::unescape(&l.value));
    let status = c.get("STATUS").map(|l| l.value.trim().to_ascii_uppercase());
    let done = c.get("COMPLETED").is_some()
        || matches!(status.as_deref(), Some("COMPLETED" | "CANCELLED"));
    Ok(Task {
        uid: text("UID"),
        title: text("SUMMARY").unwrap_or_default(),
        due,
        done,
    })
}

fn sort_tasks(tasks: &mut [Task]) {
    tasks.sort_by_key(|t| (t.due.is_none(), t.due.as_ref().map(Moment::wall_seconds)));
}

/// Every task in the file, plus the entries that could not be read.
pub fn all_tasks(path: &Path) -> Result<(Vec<Task>, Vec<Problem>), Error> {
    let text = read_text(path)?;
    let lines = ical::unfold(&text);
    let (comps, mut problems) = ical::components(&lines, "VTODO");
    let mut tasks = Vec::new();
    for c in &comps {
        match to_task(c) {
            Ok(t) => tasks.push(t),
            Err(reason) => problems.push(Problem {
                line: lines[c.begin].line_no,
                reason,
            }),
        }
    }
    sort_tasks(&mut tasks);
    problems.sort_by_key(|p| p.line);
    Ok((tasks, problems))
}

/// Tasks not done whose due date is at or before `by`. An all-day due date counts from
/// the start of that day. Times are compared as written, without time zone conversion.
pub fn due_by(path: &Path, by: &Moment) -> Result<(Vec<Task>, Vec<Problem>), Error> {
    let (tasks, problems) = all_tasks(path)?;
    let limit = by.wall_seconds();
    let tasks = tasks
        .into_iter()
        .filter(|t| !t.done && t.due.as_ref().is_some_and(|d| d.wall_seconds() <= limit))
        .collect();
    Ok((tasks, problems))
}

fn check_title(title: &str) -> Result<&str, Error> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::BadInput("task has no title".into()));
    }
    Ok(title)
}

fn check_due(due: Option<&Moment>) -> Result<(), Error> {
    due.map_or(Ok(()), Moment::check).map_err(Error::BadInput)
}

/// Adds one task, not done. It goes just before the file's last `END:VCALENDAR`;
/// everything else is kept byte for byte. A missing or empty file becomes a new list.
pub fn add_task(path: &Path, new: NewTask) -> Result<Task, Error> {
    let title = check_title(&new.title)?;
    check_due(new.due.as_ref())?;

    let mut text = read_text(path)?;
    if text.trim().is_empty() {
        text = ical::empty_calendar();
    }
    let lines = ical::unfold(&text);
    let Some(insert_at) = ical::calendar_end(&lines) else {
        return Err(Error::NotACalendar {
            path: path.to_path_buf(),
        });
    };

    let uid = ical::new_uid();
    let mut block = String::new();
    block.push_str(&ical::fold("BEGIN:VTODO"));
    block.push_str(&ical::fold(&format!("UID:{}", ical::escape(&uid))));
    block.push_str(&ical::fold(&Moment::now_utc().to_line("DTSTAMP")));
    block.push_str(&ical::fold(&format!("SUMMARY:{}", ical::escape(title))));
    if let Some(due) = &new.due {
        block.push_str(&ical::fold(&due.to_line("DUE")));
    }
    block.push_str(&ical::fold("STATUS:NEEDS-ACTION"));
    block.push_str(&ical::fold("END:VTODO"));

    let mut head = text[..insert_at].to_string();
    if !head.is_empty() && !head.ends_with('\n') {
        head.push_str("\r\n");
    }
    let out = format!("{head}{block}{}", &text[insert_at..]);
    atomic::write_atomic(path, out.as_bytes()).map_err(io_err(path))?;

    Ok(Task {
        uid: Some(uid),
        title: title.to_string(),
        due: new.due,
        done: false,
    })
}

/// Changes one task, found by UID. Only that task's own lines for the changed fields are
/// replaced (plus DTSTAMP, LAST-MODIFIED and SEQUENCE); everything else, including its
/// alarms and unknown properties, is kept. If several entries share the UID (repeat
/// exceptions), the main one (no RECURRENCE-ID) is changed.
pub fn change_task(path: &Path, change: TaskChange) -> Result<Task, Error> {
    let new_title = change.title.as_deref().map(check_title).transpose()?;
    if let Some(due) = &change.due {
        check_due(due.as_ref())?;
    }
    let text = read_text(path)?;
    let lines = ical::unfold(&text);
    let (comps, _) = ical::components(&lines, "VTODO");
    let not_found = || Error::NotFound {
        uid: change.uid.clone(),
    };
    let comp = comps
        .iter()
        .filter(|c| {
            c.get("UID")
                .is_some_and(|l| ical::unescape(&l.value) == change.uid)
        })
        .min_by_key(|c| c.get("RECURRENCE-ID").is_some())
        .ok_or_else(not_found)?;

    let now = Moment::now_utc();
    let mut drop: Vec<&str> = vec!["DTSTAMP", "LAST-MODIFIED", "SEQUENCE"];
    let mut add: Vec<String> = vec![now.to_line("DTSTAMP"), now.to_line("LAST-MODIFIED")];
    let seq = comp
        .get("SEQUENCE")
        .and_then(|l| l.value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    add.push(format!("SEQUENCE:{}", seq.saturating_add(1)));
    if let Some(title) = new_title {
        drop.push("SUMMARY");
        add.push(format!("SUMMARY:{}", ical::escape(title)));
    }
    if let Some(due) = &change.due {
        drop.extend(["DUE", "DURATION"]);
        if let Some(due) = due {
            add.push(due.to_line("DUE"));
        }
    }
    if let Some(done) = change.done {
        drop.extend(["STATUS", "COMPLETED", "PERCENT-COMPLETE"]);
        if done {
            add.push("STATUS:COMPLETED".into());
            add.push(now.to_line("COMPLETED"));
            add.push("PERCENT-COMPLETE:100".into());
        } else {
            add.push("STATUS:NEEDS-ACTION".into());
        }
    }

    let dropped: Vec<usize> = comp
        .props
        .iter()
        .filter(|(_, p)| drop.contains(&p.name.as_str()))
        .map(|(i, _)| *i)
        .collect();
    let mut block = String::new();
    for (i, l) in lines.iter().enumerate().take(comp.end).skip(comp.begin) {
        if !dropped.contains(&i) {
            block.push_str(&text[l.start..l.end]);
        }
    }
    for line in &add {
        block.push_str(&ical::fold(line));
    }
    let end_line = &lines[comp.end];
    block.push_str(&text[end_line.start..end_line.end]);

    // Check the new entry reads back before writing anything.
    let block_lines = ical::unfold(&block);
    let (new_comps, _) = ical::components(&block_lines, "VTODO");
    let task = new_comps
        .first()
        .ok_or_else(|| Error::BadInput("changed task would not read back".into()))
        .and_then(|c| to_task(c).map_err(Error::BadInput))?;

    let out = format!(
        "{}{block}{}",
        &text[..lines[comp.begin].start],
        &text[end_line.end..]
    );
    atomic::write_atomic(path, out.as_bytes()).map_err(io_err(path))?;
    Ok(task)
}

/// Runs one request against the task file at `path`.
pub fn run(path: &Path, request: Request) -> Result<Response, Error> {
    match request {
        Request::Add(new) => add_task(path, new).map(Response::Added),
        Request::Change(change) => change_task(path, change).map(Response::Changed),
        Request::Tick { uid } => change_task(
            path,
            TaskChange {
                uid,
                done: Some(true),
                ..TaskChange::default()
            },
        )
        .map(Response::Changed),
        Request::Due { by } => {
            let (tasks, problems) = due_by(path, &by)?;
            Ok(Response::Tasks { tasks, problems })
        }
        Request::All => {
            let (tasks, problems) = all_tasks(path)?;
            Ok(Response::Tasks { tasks, problems })
        }
    }
}

#[cfg(test)]
mod tests;

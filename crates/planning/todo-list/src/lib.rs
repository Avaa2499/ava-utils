//! Keeps a list of tasks. See README.md for the rules.
//!
//! Tasks are iCalendar to-dos (VTODO) in one `.ics` file this crate owns (setting `file`,
//! relative to the data folder unless absolute, default `todo.ics`). Changes rewrite only
//! the task being changed; every other byte of the file is kept.

mod moment;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use au_core::{Ctx, Level};
use cards::{Component, Logical, escape, fold, new_uid, parse_line, unescape, unfold};

pub use cards::Problem;
pub use moment::{Date, Moment, Time, Zone};

/// Default for the `file` setting, as in manifest.toml.
pub const DEFAULT_FILE: &str = "todo.ics";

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

/// What the crate is asked to do. One variant per command in manifest.toml.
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
    /// A setting's value is not usable.
    BadSetting {
        name: String,
        why: String,
    },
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
            Error::BadSetting { name, why } => write!(f, "setting {name:?}: {why}"),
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

/// Runs one request against the task file.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let path = task_file(ctx)?;
    match request {
        Request::Add(new) => {
            let task = add_task(&path, new)?;
            ctx.log(Level::Info, &format!("added task {:?}", task.title));
            Ok(Response::Added(task))
        }
        Request::Change(change) => change_task(&path, change, ctx).map(Response::Changed),
        Request::Tick { uid } => change_task(
            &path,
            TaskChange {
                uid,
                done: Some(true),
                ..TaskChange::default()
            },
            ctx,
        )
        .map(Response::Changed),
        Request::Due { by } => {
            let (tasks, problems) = due_by(&path, &by, ctx)?;
            Ok(Response::Tasks { tasks, problems })
        }
        Request::All => {
            let (tasks, problems) = all_tasks(&path, ctx)?;
            Ok(Response::Tasks { tasks, problems })
        }
    }
}

/// The task file: the `file` setting, relative to the data folder unless absolute.
fn task_file(ctx: &dyn Ctx<Response>) -> Result<PathBuf, Error> {
    let file = ctx
        .setting("file")
        .unwrap_or_else(|| DEFAULT_FILE.to_string());
    if file.trim().is_empty() {
        return Err(Error::BadSetting {
            name: "file".into(),
            why: "empty".into(),
        });
    }
    Ok(ctx.data_dir().join(file))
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

/// Byte offset of the start of the last `END:VCALENDAR` line, if any.
fn calendar_end(lines: &[Logical]) -> Option<usize> {
    lines
        .iter()
        .rev()
        .find(|l| {
            parse_line(l.text.trim()).is_ok_and(|cl| {
                cl.name == "END" && cl.value.trim().eq_ignore_ascii_case("VCALENDAR")
            })
        })
        .map(|l| l.start)
}

/// A new, empty calendar file's text.
fn empty_calendar() -> String {
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//ava-utils//EN\r\nEND:VCALENDAR\r\n".to_string()
}

/// Turns one VTODO into a Task, or says why it cannot.
fn to_task(c: &Component) -> Result<Task, String> {
    let due = c.get("DUE").map(Moment::from_line).transpose()?;
    let text = |name| c.get(name).map(|l| unescape(&l.value));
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
fn all_tasks(path: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(Vec<Task>, Vec<Problem>), Error> {
    let text = read_text(path)?;
    let lines = unfold(&text);
    let (comps, mut problems) = cards::components(&lines, "VTODO");
    let mut tasks = Vec::new();
    for c in &comps {
        match to_task(c) {
            Ok(t) => tasks.push(t),
            Err(reason) => problems.push(Problem {
                line: lines[c.begin].line_no,
                reason,
            }),
        }
        ctx.progress();
    }
    sort_tasks(&mut tasks);
    problems.sort_by_key(|p| p.line);
    if !problems.is_empty() {
        ctx.log(
            Level::Yellow,
            &format!(
                "{}: {} entries could not be read",
                path.display(),
                problems.len()
            ),
        );
    }
    Ok((tasks, problems))
}

/// Tasks not done whose due date is at or before `by`. An all-day due date counts from
/// the start of that day. Times are compared as written, without time zone conversion.
fn due_by(
    path: &Path,
    by: &Moment,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(Vec<Task>, Vec<Problem>), Error> {
    let (tasks, problems) = all_tasks(path, ctx)?;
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
fn add_task(path: &Path, new: NewTask) -> Result<Task, Error> {
    let title = check_title(&new.title)?;
    check_due(new.due.as_ref())?;

    let mut text = read_text(path)?;
    if text.trim().is_empty() {
        text = empty_calendar();
    }
    let lines = unfold(&text);
    let Some(insert_at) = calendar_end(&lines) else {
        return Err(Error::NotACalendar {
            path: path.to_path_buf(),
        });
    };

    let uid = new_uid();
    let mut block = String::new();
    block.push_str(&fold("BEGIN:VTODO"));
    block.push_str(&fold(&format!("UID:{}", escape(&uid))));
    block.push_str(&fold(&Moment::now_utc().to_line("DTSTAMP")));
    block.push_str(&fold(&format!("SUMMARY:{}", escape(title))));
    if let Some(due) = &new.due {
        block.push_str(&fold(&due.to_line("DUE")));
    }
    block.push_str(&fold("STATUS:NEEDS-ACTION"));
    block.push_str(&fold("END:VTODO"));

    let mut head = text[..insert_at].to_string();
    if !head.is_empty() && !head.ends_with('\n') {
        head.push_str("\r\n");
    }
    let out = format!("{head}{block}{}", &text[insert_at..]);
    cards::write_atomic(path, out.as_bytes()).map_err(io_err(path))?;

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
fn change_task(
    path: &Path,
    change: TaskChange,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Task, Error> {
    let new_title = change.title.as_deref().map(check_title).transpose()?;
    if let Some(due) = &change.due {
        check_due(due.as_ref())?;
    }
    let text = read_text(path)?;
    let lines = unfold(&text);
    let (comps, _) = cards::components(&lines, "VTODO");
    let not_found = || Error::NotFound {
        uid: change.uid.clone(),
    };
    let comp = comps
        .iter()
        .filter(|c| {
            c.get("UID")
                .is_some_and(|l| unescape(&l.value) == change.uid)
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
        add.push(format!("SUMMARY:{}", escape(title)));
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
        block.push_str(&fold(line));
    }
    let end_line = &lines[comp.end];
    block.push_str(&text[end_line.start..end_line.end]);

    // Check the new entry reads back before writing anything.
    let block_lines = unfold(&block);
    let (new_comps, _) = cards::components(&block_lines, "VTODO");
    let task = new_comps
        .first()
        .ok_or_else(|| Error::BadInput("changed task would not read back".into()))
        .and_then(|c| to_task(c).map_err(Error::BadInput))?;

    let out = format!(
        "{}{block}{}",
        &text[..lines[comp.begin].start],
        &text[end_line.end..]
    );
    cards::write_atomic(path, out.as_bytes()).map_err(io_err(path))?;
    ctx.log(
        Level::Info,
        &format!("changed task {:?} ({})", task.title, change.uid),
    );
    Ok(task)
}

#[cfg(test)]
mod tests;

//! Read a fresh snapshot of the system logs.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

mod parse;
mod sources;
#[cfg(test)]
mod tests;

/// Longest log line kept. A longer line is dropped as unreadable.
pub(crate) const MAX_LINE_BYTES: usize = 1024 * 1024;
/// Most log lines kept from all sources together.
pub(crate) const MAX_LINES: usize = 100_000;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    /// Bounds are inclusive. Program and syslog priority are exact matches.
    Read {
        from_ms: Option<i64>,
        to_ms: Option<i64>,
        program: Option<String>,
        priority: Option<u8>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    pub time_ms: i64,
    pub program: Option<String>,
    /// Syslog severity from 0 (emergency) to 7 (debug), when recorded.
    pub priority: Option<u8>,
    /// Untrusted text from the source.
    pub message: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadIssue {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub lines: Vec<LogLine>,
    pub issues: Vec<ReadIssue>,
}

impl Response {
    fn skip(&mut self, ctx: &mut dyn Ctx<Self>, path: &Path, reason: impl fmt::Display) {
        ctx.log(Level::Yellow, &format!("Skipped {path:?}: {reason}"));
        self.issues.push(ReadIssue {
            path: path.into(),
            reason: reason.to_string(),
        });
    }
}

pub(crate) struct Filter {
    pub(crate) from_ms: Option<i64>,
    pub(crate) to_ms: Option<i64>,
    pub(crate) program: Option<String>,
    pub(crate) priority: Option<u8>,
}

impl Filter {
    pub(crate) fn keeps(&self, line: &LogLine) -> bool {
        self.from_ms.is_none_or(|from| line.time_ms >= from)
            && self.to_ms.is_none_or(|to| line.time_ms <= to)
            && self
                .program
                .as_ref()
                .is_none_or(|program| line.program.as_ref() == Some(program))
            && self
                .priority
                .is_none_or(|priority| line.priority == Some(priority))
    }
}

pub(crate) struct Budget {
    remaining: usize,
    cut: bool,
}

impl Budget {
    pub(crate) fn new() -> Self {
        Self {
            remaining: MAX_LINES,
            cut: false,
        }
    }

    pub(crate) fn cut(&self) -> bool {
        self.cut
    }

    /// Keeps the line while the cap allows it. A line over the cap sets the cut.
    pub(crate) fn keep(&mut self, line: LogLine, lines: &mut Vec<LogLine>) -> bool {
        if self.remaining == 0 {
            self.cut = true;
            return false;
        }
        self.remaining -= 1;
        lines.push(line);
        true
    }
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidRange { from_ms: i64, to_ms: i64 },
    InvalidPriority(u8),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidRange { from_ms, to_ms } => {
                write!(f, "start time {from_ms} is after end time {to_ms}")
            }
            Self::InvalidPriority(priority) => write!(f, "invalid syslog priority {priority}"),
        }
    }
}

impl std::error::Error for Error {}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut response = Response::default();
    let data = ctx.data_dir().to_path_buf();
    clean_temps(&data, ctx, &mut response);
    clean_temps(&data.join("logs"), ctx, &mut response);

    let Request::Read {
        from_ms,
        to_ms,
        program,
        priority,
    } = request;
    if let (Some(from_ms), Some(to_ms)) = (from_ms, to_ms)
        && from_ms > to_ms
    {
        return Err(Error::InvalidRange { from_ms, to_ms });
    }
    if let Some(priority) = priority.filter(|&priority| priority > 7) {
        return Err(Error::InvalidPriority(priority));
    }
    let log_dir = setting_path(ctx, "log_dir", "/var/log")?;
    let dmesg = setting_path(ctx, "dmesg_path", "/usr/bin/dmesg")?;
    let journal = setting_path(ctx, "journalctl_path", "/usr/bin/journalctl")?;

    let filter = Filter {
        from_ms,
        to_ms,
        program,
        priority,
    };
    let mut budget = Budget::new();
    let mut kernel = Vec::new();
    let mut journal_lines = Vec::new();
    sources::files(&log_dir, &data, ctx, &mut response, &filter, &mut budget);
    if !budget.cut() {
        sources::kernel(
            &dmesg,
            ctx,
            &mut response,
            &mut kernel,
            &filter,
            &mut budget,
        );
    }
    if !budget.cut() {
        sources::journal(
            &journal,
            ctx,
            &mut response,
            &mut journal_lines,
            &filter,
            &mut budget,
        );
    }
    merge(&mut response.lines, kernel);
    merge(&mut response.lines, journal_lines);

    response.lines.retain(|line| filter.keeps(line));
    response.lines.sort_by(|a, b| {
        (a.time_ms, &a.program, a.priority, &a.message)
            .cmp(&(b.time_ms, &b.program, b.priority, &b.message))
    });
    response
        .issues
        .sort_by(|a, b| (&a.path, &a.reason).cmp(&(&b.path, &b.reason)));
    Ok(response)
}

fn setting_path(
    ctx: &dyn Ctx<Response>,
    name: &'static str,
    default: &str,
) -> Result<PathBuf, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    let path = Path::new(&value);
    if !path.is_absolute() || value.contains('\0') {
        return Err(Error::InvalidSetting { name, value });
    }
    Ok(path.into())
}

// Plain syslog can omit both milliseconds and severity. Pair copies in the
// same second and keep the most precise timestamp and the known severity.
fn merge(primary: &mut Vec<LogLine>, secondary: Vec<LogLine>) {
    fn key(line: &LogLine) -> (i64, Option<&str>, &str) {
        (
            line.time_ms.div_euclid(1000),
            line.program.as_deref(),
            &line.message,
        )
    }

    let mut copies = HashMap::<_, VecDeque<_>>::new();
    for (index, line) in primary.iter().enumerate() {
        copies
            .entry(key(line))
            .or_default()
            .push_back((index, line));
    }
    let pairs: Vec<_> = secondary
        .iter()
        .map(|line| {
            let candidates = copies.get_mut(&key(line))?;
            let position = candidates.iter().position(|(_, primary)| {
                (primary.priority.is_none()
                    || line.priority.is_none()
                    || primary.priority == line.priority)
                    && (primary.time_ms == line.time_ms
                        || primary.time_ms % 1000 == 0
                        || line.time_ms % 1000 == 0)
            })?;
            candidates.remove(position).map(|(index, _)| index)
        })
        .collect();
    for (line, same) in secondary.into_iter().zip(pairs) {
        if let Some(index) = same {
            let primary = &mut primary[index];
            primary.priority = primary.priority.or(line.priority);
            if primary.time_ms % 1000 == 0 {
                primary.time_ms = line.time_ms;
            }
        } else {
            primary.push(line);
        }
    }
}

fn clean_temps(folder: &Path, ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let entries = match fs::symlink_metadata(folder) {
        Ok(metadata) if metadata.is_dir() => fs::read_dir(folder),
        Ok(_) => return,
        Err(error) => Err(error),
    };
    let entries = match entries {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => return response.skip(ctx, folder, error),
    };
    let now = SystemTime::now();
    for entry in entries {
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                response.skip(ctx, folder, error);
                continue;
            }
        };
        let name = entry.file_name();
        let is_temp = name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        if !is_temp {
            continue;
        }
        let result = (|| -> io::Result<bool> {
            let metadata = entry.metadata()?;
            let old = metadata.is_file()
                && now
                    .duration_since(metadata.modified()?)
                    .is_ok_and(|age| age > Duration::from_secs(3600));
            if old {
                fs::remove_file(entry.path())?;
            }
            Ok(old)
        })();
        match result {
            Ok(true) => ctx.log(
                Level::Info,
                &format!("Removed old temp file {:?}", entry.path()),
            ),
            Ok(false) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => response.skip(ctx, &entry.path(), error),
        }
    }
}

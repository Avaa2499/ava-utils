//! Turn an explicit crash signal into a local report.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod crate_logs;
mod evidence;
mod store;
#[cfg(test)]
mod tests;

pub use process_watchdog::Crash;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Report { signal: Signal },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Crash(Crash),
    RuntimeError {
        program: String,
        time_ms: u64,
        detail: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub report_path: PathBuf,
    pub report: Report,
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub program: String,
    pub kind: String,
    pub pid: Option<u64>,
    pub first_time_ms: u64,
    pub time_ms: u64,
    pub occurrences: u64,
    pub detail: String,
    pub kernel_message: Option<String>,
    pub core_dumped: bool,
    pub logs: Vec<log_reader::LogLine>,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidSignal,
    Stopped,
    Io(io::Error),
    Record(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidSignal => {
                f.write_str("signal needs a program, a crash kind, and a valid time and PID")
            }
            Self::Stopped => f.write_str("stopped before recording the crash"),
            Self::Io(error) => error.fmt(f),
            Self::Record(error) => write!(f, "crash record: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Record(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Record(error)
    }
}

const LOG_SETTINGS: [(&str, &str); 3] = [
    ("log_dir", "/var/log"),
    ("dmesg_path", "/usr/bin/dmesg"),
    ("journalctl_path", "/usr/bin/journalctl"),
];

fn path_setting(
    ctx: &dyn Ctx<Response>,
    name: &'static str,
    default: &str,
) -> Result<PathBuf, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    if !Path::new(&value).is_absolute() || value.contains('\0') {
        return Err(Error::InvalidSetting { name, value });
    }
    Ok(value.into())
}

fn retention(ctx: &dyn Ctx<Response>) -> Result<Duration, Error> {
    let value = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    value
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting {
            name: "job_memory_days",
            value,
        })
}

fn key(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let retention = retention(ctx)?;
    let coredump_dir = path_setting(ctx, "coredump_dir", "/var/lib/systemd/coredump")?;
    for (name, default) in LOG_SETTINGS {
        path_setting(ctx, name, default)?;
    }

    let root = ctx.data_dir().to_path_buf();
    let crate_logs_dir = match ctx.setting("crate_logs_dir").as_deref() {
        None | Some("") => root.parent().map(Path::to_path_buf),
        Some(path) if Path::new(path).is_absolute() && !path.contains('\0') => Some(path.into()),
        Some(path) => {
            return Err(Error::InvalidSetting {
                name: "crate_logs_dir",
                value: path.into(),
            });
        }
    };
    let jobs = root.join("jobs");
    let reports = root.join("reports");
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".lock"))?;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => {
                if ctx.stopping() {
                    return Err(Error::Stopped);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    fs::create_dir_all(&jobs)?;
    fs::create_dir_all(&reports)?;
    // Make the subdirectories durable before publishing a pending transaction.
    store::sync_dir(&root)?;
    let recovered = store::recover(&jobs, &reports, ctx)?;

    let mut warnings = Vec::new();
    for dir in [
        &root,
        &jobs,
        &reports,
        &root.join("logs"),
        &root.join("run"),
    ] {
        store::clean(dir, None, ctx, &mut warnings);
    }
    let job = format!("job-{}.json", key(&[ctx.job_id()]));
    store::clean(
        &jobs,
        Some((retention, recovered.as_deref().unwrap_or(""))),
        ctx,
        &mut warnings,
    );
    if let Some(reply) = store::load(&jobs.join(&job))? {
        return Ok(reply);
    }
    if ctx.stopping() {
        return Err(Error::Stopped);
    }

    let Request::Report { signal } = request;
    let crash = match signal {
        Signal::Crash(crash) => crash,
        Signal::RuntimeError {
            program,
            time_ms,
            detail,
        } => Crash {
            program,
            pid: None,
            time_ms,
            source: "runtime".into(),
            kind: "runtime-error".into(),
            detail,
        },
    };
    if [&crash.program, &crash.kind]
        .iter()
        .any(|s| s.is_empty() || s.chars().any(char::is_control))
        || crash.pid == Some(0)
        || i64::try_from(crash.time_ms).is_err()
    {
        return Err(Error::InvalidSignal);
    }

    let group = format!("{}.json", key(&[&crash.program, &crash.kind]));
    let path = reports.join(&group);
    let mut record: Option<store::Record> = store::load(&path)?;
    let occurrence = (crash.time_ms, crash.pid);
    let seen = record
        .as_ref()
        .is_some_and(|r| r.events.contains(&occurrence));
    if !seen {
        if record
            .as_ref()
            .is_none_or(|r| occurrence >= (r.report.time_ms, r.report.pid))
        {
            let report = evidence::collect(
                crash,
                &coredump_dir,
                crate_logs_dir.as_deref(),
                ctx,
                &mut warnings,
            )?;
            record = Some(store::Record {
                report,
                events: record.map_or_else(Default::default, |r| r.events),
            });
        }
        if let Some(record) = &mut record {
            record.events.insert(occurrence);
            record.report.occurrences = record.events.len() as u64;
            if let Some((first, _)) = record.events.first() {
                record.report.first_time_ms = *first;
            }
        }
    }
    let record = record.ok_or(Error::InvalidSignal)?;
    let reply = Response {
        report_path: path,
        report: record.report,
        warnings,
    };
    store::commit(
        &jobs,
        &reports,
        job,
        (!seen).then_some(record.events),
        reply,
        ctx,
    )
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, message: String) {
    ctx.log(Level::Yellow, &message);
    warnings.push(message);
}

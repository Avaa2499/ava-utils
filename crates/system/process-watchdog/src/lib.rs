//! process-watchdog: programs + readings → "X crashed" or "X is using too much".

mod crashes;
mod store;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use au_core::Ctx;
use serde::{Deserialize, Serialize};

pub use crashes::Crash;
use store::{Sample, Seen, State};

const HOUR_MS: u64 = 3_600_000;
const GB: f64 = 1_000_000_000.0;

/// One running program, as process-lister gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub pid: u64,
    pub name: String,
    pub cpu_time_ms: u64,
    pub resident_memory_bytes: u64,
    pub start_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Record { at_ms: u64, processes: Vec<Reading> },
    Usage { at_ms: Option<u64> },
    Crashes { since_ms: u64 },
    Expect { program: String },
    Unexpect { program: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    pub cpu_hours: f64,
    pub memory_gb_hours: f64,
    pub expected: bool,
    pub flagged: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Response {
    Recorded {
        programs: usize,
        processes: usize,
    },
    Usage {
        window_hours: u64,
        programs: Vec<Program>,
    },
    Crashes {
        crashes: Vec<Crash>,
        warnings: Vec<String>,
    },
    Expected {
        program: String,
        expected: bool,
    },
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidProgram(String),
    InvalidJobId(String),
    OutOfOrder { at_ms: u64, last_at_ms: u64 },
    CorruptState(String),
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => {
                write!(f, "setting {name} has an invalid value {value:?}")
            }
            Self::InvalidProgram(name) => write!(f, "invalid program name {name:?}"),
            Self::InvalidJobId(id) => write!(f, "invalid job ID {id:?}"),
            Self::OutOfOrder { at_ms, last_at_ms } => write!(
                f,
                "reading at {at_ms} is older than the last one recorded, at {last_at_ms}"
            ),
            Self::CorruptState(what) => write!(f, "state cannot be used: {what}"),
            Self::Stopped => f.write_str("process-watchdog job stopped"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

struct Settings {
    window_ms: u64,
    cpu_threshold: f64,
    memory_threshold: f64,
    retention: Duration,
}

fn text(ctx: &dyn Ctx<Response>, name: &str, default: &str) -> String {
    ctx.setting(name).unwrap_or_else(|| default.into())
}

fn whole(ctx: &dyn Ctx<Response>, name: &'static str, default: &str) -> Result<u64, Error> {
    let value = text(ctx, name, default);
    match value.parse::<u64>() {
        Ok(n) if n > 0 || name == "job_memory_days" => Ok(n),
        _ => Err(Error::InvalidSetting { name, value }),
    }
}

fn limit(ctx: &dyn Ctx<Response>, name: &'static str, default: &str) -> Result<f64, Error> {
    let value = text(ctx, name, default);
    match value.parse::<f64>() {
        Ok(n) if n.is_finite() && n >= 0.0 => Ok(n),
        _ => Err(Error::InvalidSetting { name, value }),
    }
}

fn read_settings(ctx: &dyn Ctx<Response>) -> Result<Settings, Error> {
    let window_ms = whole(ctx, "window_hours", "24")?
        .checked_mul(HOUR_MS)
        .ok_or_else(|| Error::InvalidSetting {
            name: "window_hours",
            value: text(ctx, "window_hours", "24"),
        })?;
    let retention = whole(ctx, "job_memory_days", "7")?
        .checked_mul(86_400)
        .ok_or_else(|| Error::InvalidSetting {
            name: "job_memory_days",
            value: text(ctx, "job_memory_days", "7"),
        })?;
    Ok(Settings {
        window_ms,
        cpu_threshold: limit(ctx, "cpu_hours_threshold", "2")?,
        memory_threshold: limit(ctx, "memory_gb_hours_threshold", "48")?,
        retention: Duration::from_secs(retention),
    })
}

fn valid_program(name: &str) -> Result<(), Error> {
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(Error::InvalidProgram(name.to_string()));
    }
    Ok(())
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let settings = read_settings(ctx)?;
    let data = ctx.data_dir().to_path_buf();
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join(".lock"))?;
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
    let hour = Duration::from_secs(3600);
    store::remove_old_temp(&data, hour, ctx)?;
    store::remove_old_temp(&jobs, hour, ctx)?;
    store::prune_replies(&jobs, settings.retention)?;

    match request {
        Request::Usage { at_ms } => usage(&data, &settings, at_ms.unwrap_or_else(store::now_ms)),
        Request::Crashes { since_ms } => find_crashes(ctx, since_ms),
        Request::Record { at_ms, processes } => change(
            Change::Record { at_ms, processes },
            ctx,
            &data,
            &jobs,
            &settings,
        ),
        Request::Expect { program } => {
            change(Change::Expect(program), ctx, &data, &jobs, &settings)
        }
        Request::Unexpect { program } => {
            change(Change::Unexpect(program), ctx, &data, &jobs, &settings)
        }
    }
}

enum Change {
    Record { at_ms: u64, processes: Vec<Reading> },
    Expect(String),
    Unexpect(String),
}

fn find_crashes(ctx: &mut dyn Ctx<Response>, since_ms: u64) -> Result<Response, Error> {
    let crates_dir = match text(ctx, "crates_dir", "") {
        empty if empty.is_empty() => ctx.data_dir().parent().map(PathBuf::from),
        set => Some(PathBuf::from(set)),
    };
    let sources = crashes::Sources {
        kernel_log: text(ctx, "kernel_log", "/dev/kmsg").into(),
        boot_time_file: text(ctx, "boot_time_file", "/proc/stat").into(),
        coredump_dir: text(ctx, "coredump_dir", "/var/lib/systemd/coredump").into(),
        crates_dir,
        systemctl: text(ctx, "systemctl", "systemctl"),
    };
    let found = crashes::find(ctx, &sources, since_ms);
    Ok(Response::Crashes {
        crashes: found.crashes,
        warnings: found.warnings,
    })
}

fn usage(data: &std::path::Path, settings: &Settings, at_ms: u64) -> Result<Response, Error> {
    let state = store::load_state(data)?;
    let start = at_ms.saturating_sub(settings.window_ms);
    let mut totals: BTreeMap<&str, (u128, u128)> = BTreeMap::new();
    for sample in &state.samples {
        if sample.at_ms > start && sample.at_ms <= at_ms {
            let total = totals.entry(&sample.program).or_default();
            total.0 += u128::from(sample.cpu_ms);
            total.1 += u128::from(sample.byte_ms);
        }
    }
    let mut programs: Vec<Program> = totals
        .into_iter()
        .map(|(name, (cpu_ms, byte_ms))| {
            let cpu_hours = cpu_ms as f64 / HOUR_MS as f64;
            let memory_gb_hours = byte_ms as f64 / GB / HOUR_MS as f64;
            let expected = state.expected.contains(name);
            Program {
                name: name.to_string(),
                cpu_hours,
                memory_gb_hours,
                expected,
                flagged: !expected
                    && (cpu_hours > settings.cpu_threshold
                        || memory_gb_hours > settings.memory_threshold),
            }
        })
        .collect();
    programs.sort_by(|a, b| {
        b.cpu_hours
            .total_cmp(&a.cpu_hours)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(Response::Usage {
        window_hours: settings.window_ms / HOUR_MS,
        programs,
    })
}

/// The commands that change something: done once per job ID.
fn change(
    request: Change,
    ctx: &mut dyn Ctx<Response>,
    data: &std::path::Path,
    jobs: &std::path::Path,
    settings: &Settings,
) -> Result<Response, Error> {
    match &request {
        Change::Expect(program) | Change::Unexpect(program) => valid_program(program)?,
        Change::Record { processes, .. } => {
            for reading in processes {
                valid_program(&reading.name)?;
            }
        }
    }
    let key = store::job_key(ctx.job_id())?;
    if let Some(reply) = store::read_reply(jobs, &key) {
        return Ok(reply);
    }
    let reply = match &request {
        Change::Record { processes, .. } => Response::Recorded {
            programs: processes
                .iter()
                .map(|p| p.name.as_str())
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            processes: processes.len(),
        },
        Change::Expect(program) => Response::Expected {
            program: program.clone(),
            expected: true,
        },
        Change::Unexpect(program) => Response::Expected {
            program: program.clone(),
            expected: false,
        },
    };
    let mut state = store::load_state(data)?;
    let now = store::now_ms();
    let kept_after = now.saturating_sub(settings.retention.as_millis() as u64);
    state.applied.retain(|_, at| *at > kept_after);
    if !state.applied.contains_key(&key) {
        match request {
            Change::Record { at_ms, processes } => {
                record(&mut state, ctx, settings, at_ms, processes)?;
            }
            Change::Expect(program) => {
                state.expected.insert(program);
            }
            Change::Unexpect(program) => {
                state.expected.remove(&program);
            }
        }
        state.applied.insert(key.clone(), now);
        store::save_state(data, &state)?;
    }
    store::write_reply(jobs, &key, &reply)?;
    Ok(reply)
}

fn record(
    state: &mut State,
    ctx: &mut dyn Ctx<Response>,
    settings: &Settings,
    at_ms: u64,
    processes: Vec<Reading>,
) -> Result<(), Error> {
    if at_ms < state.last_at_ms {
        return Err(Error::OutOfOrder {
            at_ms,
            last_at_ms: state.last_at_ms,
        });
    }
    let window_start = at_ms.saturating_sub(settings.window_ms);
    let mut per_program: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut seen: BTreeMap<(u64, u64, String), Seen> = BTreeMap::new();
    for reading in processes {
        ctx.progress();
        let before = state.seen.iter().find(|s| {
            s.pid == reading.pid
                && s.start_time_ms == reading.start_time_ms
                && s.name == reading.name
        });
        let (cpu_ms, byte_ms) = match before {
            Some(prev) => {
                let cpu = if reading.cpu_time_ms >= prev.cpu_time_ms {
                    reading.cpu_time_ms - prev.cpu_time_ms
                } else {
                    reading.cpu_time_ms
                };
                let gap = at_ms - prev.at_ms;
                let bytes = if gap <= settings.window_ms {
                    reading.resident_memory_bytes.saturating_mul(gap)
                } else {
                    0
                };
                (cpu, bytes)
            }
            None if reading.start_time_ms >= window_start => (reading.cpu_time_ms, 0),
            None => (0, 0),
        };
        let total = per_program.entry(reading.name.clone()).or_default();
        total.0 = total.0.saturating_add(cpu_ms);
        total.1 = total.1.saturating_add(byte_ms);
        seen.insert(
            (reading.pid, reading.start_time_ms, reading.name.clone()),
            Seen {
                pid: reading.pid,
                name: reading.name,
                start_time_ms: reading.start_time_ms,
                cpu_time_ms: reading.cpu_time_ms,
                at_ms,
            },
        );
    }
    state.samples.retain(|s| s.at_ms > window_start);
    for (program, (cpu_ms, byte_ms)) in per_program {
        if cpu_ms > 0 || byte_ms > 0 {
            state.samples.push(Sample {
                program,
                at_ms,
                cpu_ms,
                byte_ms,
            });
        }
    }
    state.seen = seen.into_values().collect();
    state.last_at_ms = at_ms;
    Ok(())
}

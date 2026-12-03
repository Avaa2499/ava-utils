//! Read Linux system counters and hardware sensors on request.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

mod hwmon;
mod procfs;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Read,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// Percent of aggregate CPU time spent busy during the sample window.
    pub cpu_use_percent: Option<f64>,
    /// Busy percent by CPU number for cores present in both snapshots with elapsed time.
    pub cpu_core_use_percent: BTreeMap<u32, f64>,
    pub memory: Option<Memory>,
    pub temperatures: Vec<Sensor>,
    pub fan_speeds: Vec<Sensor>,
    pub unreadable: Vec<Unreadable>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub total_bytes: u64,
    /// Total bytes minus the kernel's estimate of available bytes.
    pub used_bytes: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sensor {
    pub chip: String,
    pub path: PathBuf,
    pub label: Option<String>,
    /// Millidegrees Celsius for temperatures, revolutions per minute for fans.
    pub value: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreadable {
    pub path: PathBuf,
    pub error: String,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
        }
    }
}

impl std::error::Error for Error {}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let name = "cpu_window_ms";
    let value = ctx.setting(name).unwrap_or_else(|| "250".into());
    let window_ms = value
        .parse::<u64>()
        .ok()
        .filter(|ms| *ms > 0)
        .ok_or(Error::InvalidSetting { name, value })?;
    let mut response = Response::default();
    clean_temps(ctx, &mut response);
    let proc_root = root(ctx, "proc_root", "/proc")?;
    let sys_root = root(ctx, "sys_root", "/sys")?;
    match request {
        Request::Read => {
            let stat = proc_root.join("stat");
            if let Some(before) = read(&stat, ctx, &mut response, procfs::cpu) {
                thread::sleep(Duration::from_millis(window_ms));
                if let Some(after) = read(&stat, ctx, &mut response, procfs::cpu) {
                    (response.cpu_use_percent, response.cpu_core_use_percent) =
                        after.use_since(&before);
                }
            }
            response.memory = read(
                &proc_root.join("meminfo"),
                ctx,
                &mut response,
                procfs::memory,
            );
            hwmon::read(&sys_root.join("class/hwmon"), ctx, &mut response);
        }
    }
    response.temperatures.sort_by(|a, b| a.path.cmp(&b.path));
    response.fan_speeds.sort_by(|a, b| a.path.cmp(&b.path));
    response.unreadable.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(response)
}

fn root(ctx: &dyn Ctx<Response>, name: &'static str, default: &str) -> Result<PathBuf, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    if value.is_empty() || value.contains('\0') {
        return Err(Error::InvalidSetting { name, value });
    }
    Ok(ctx.data_dir().join(value))
}

fn warn(
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
    path: &Path,
    error: impl fmt::Display,
) {
    ctx.log(Level::Yellow, &format!("{}: {error}", path.display()));
    response.unreadable.push(Unreadable {
        path: path.into(),
        error: error.to_string(),
    });
}

fn read<T>(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
    parse: impl FnOnce(&str) -> io::Result<T>,
) -> Option<T> {
    if ctx.stopping() {
        return None;
    }
    let result = fs::read_to_string(path).and_then(|text| parse(&text));
    ctx.progress();
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            warn(ctx, response, path, error);
            None
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn clean_temps(ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let folder = ctx.data_dir().to_path_buf();
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) => {
            warn(ctx, response, &folder, error);
            return;
        }
    };
    let now = SystemTime::now();
    for entry in entries {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn(ctx, response, &folder, error);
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
        let path = entry.path();
        let remove_old = || -> io::Result<bool> {
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.is_file()
                && now
                    .duration_since(metadata.modified()?)
                    .is_ok_and(|age| age > Duration::from_secs(3_600))
            {
                fs::remove_file(&path)?;
                return Ok(true);
            }
            Ok(false)
        };
        match remove_old() {
            Ok(true) => ctx.log(
                Level::Info,
                &format!("Removed old temp file {}", path.display()),
            ),
            Ok(false) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => warn(ctx, response, &path, error),
        }
    }
}

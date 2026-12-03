//! Read a fresh snapshot of Linux processes.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

mod procfs;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    List,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub processes: Vec<Process>,
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    pub pid: u64,
    pub name: String,
    /// User and system CPU time consumed by this process.
    pub cpu_time_ms: u64,
    pub resident_memory_bytes: u64,
    pub start_time_ms: u64,
    pub uid: u64,
    pub owner: Option<String>,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    Read { path: PathBuf, source: io::Error },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::Read { path, source } => write!(f, "cannot read {}: {source}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidSetting { .. } => None,
            Self::Read { source, .. } => Some(source),
        }
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut response = Response::default();
    clean_temp_files(ctx, &mut response);
    let proc_root = path_setting(ctx, "proc_root", "/proc")?;
    let passwd = path_setting(ctx, "passwd", "/etc/passwd")?;
    let value = ctx
        .setting("ticks_per_second")
        .unwrap_or_else(|| "100".into());
    let ticks = value
        .parse::<NonZeroU64>()
        .map_err(|_| Error::InvalidSetting {
            name: "ticks_per_second",
            value,
        })?;

    match request {
        Request::List => list(&proc_root, &passwd, ticks, ctx, response),
    }
}

fn path_setting(
    ctx: &dyn Ctx<Response>,
    name: &'static str,
    default: &str,
) -> Result<PathBuf, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    if value.is_empty() || value.contains('\0') {
        return Err(Error::InvalidSetting { name, value });
    }
    Ok(value.into())
}

fn list(
    root: &Path,
    passwd: &Path,
    ticks: NonZeroU64,
    ctx: &mut dyn Ctx<Response>,
    mut response: Response,
) -> Result<Response, Error> {
    if ctx.stopping() {
        return Ok(response);
    }
    let entries = fs::read_dir(root).map_err(|source| Error::Read {
        path: root.into(),
        source,
    })?;
    let stat = root.join("stat");
    let boot_ms =
        procfs::boot_time_ms(&stat).map_err(|source| Error::Read { path: stat, source })?;
    ctx.progress();
    let owners = read_owners(passwd, ctx, &mut response);

    for entry in entries {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn(
                    ctx,
                    &mut response,
                    format!("Cannot read an entry in {}: {error}", root.display()),
                );
                continue;
            }
        };
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u64>().ok())
        else {
            continue;
        };
        match procfs::process(&entry.path(), pid, boot_ms, ticks, &owners) {
            Ok(process) => response.processes.push(process),
            Err(error) => warn(
                ctx,
                &mut response,
                format!("Cannot read PID {pid}: {error}"),
            ),
        }
    }
    response
        .processes
        .sort_unstable_by_key(|process| process.pid);
    Ok(response)
}

fn read_owners(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
    response: &mut Response,
) -> HashMap<u64, String> {
    let mut owners = HashMap::new();
    let contents = fs::read_to_string(path);
    ctx.progress();
    match contents {
        Ok(contents) => {
            for (index, line) in contents.lines().enumerate() {
                if ctx.stopping() {
                    break;
                }
                ctx.progress();
                if line.trim().is_empty() || line.starts_with('#') {
                    continue;
                }
                let mut fields = line.split(':');
                let name = fields.next().filter(|name| !name.is_empty());
                let uid = fields.nth(1).and_then(|value| value.parse::<u64>().ok());
                if let (Some(name), Some(uid)) = (name, uid) {
                    owners.entry(uid).or_insert_with(|| name.into());
                } else {
                    warn(
                        ctx,
                        response,
                        format!(
                            "Invalid owner record in {} on line {}",
                            path.display(),
                            index + 1
                        ),
                    );
                }
            }
        }
        Err(error) => warn(
            ctx,
            response,
            format!("Cannot read {}: {error}", path.display()),
        ),
    }
    owners
}

fn clean_temp_files(ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let folder = ctx.data_dir().to_path_buf();
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) => {
            warn(
                ctx,
                response,
                format!("Cannot read {}: {error}", folder.display()),
            );
            return;
        }
    };
    let now = SystemTime::now();
    for entry in entries {
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warn(
                    ctx,
                    response,
                    format!("Cannot read an entry in {}: {error}", folder.display()),
                );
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
        let remove_if_old = || -> io::Result<bool> {
            let metadata = entry.metadata()?;
            let old = metadata.is_file()
                && now
                    .duration_since(metadata.modified()?)
                    .is_ok_and(|age| age > Duration::from_secs(3_600));
            if old {
                fs::remove_file(entry.path())?;
            }
            Ok(old)
        };
        match remove_if_old() {
            Ok(true) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
            Ok(false) => {}
            // Another job may already have removed it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => warn(
                ctx,
                response,
                format!("Cannot clean temp file {name:?}: {error}"),
            ),
        }
    }
}

fn warn(ctx: &mut dyn Ctx<Response>, response: &mut Response, message: String) {
    ctx.log(Level::Yellow, &message);
    response.warnings.push(message);
}

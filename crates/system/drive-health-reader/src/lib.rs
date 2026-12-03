//! Read SMART data from UDisks on demand.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

mod udisks;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Read,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub drives: Vec<Drive>,
    pub warnings: Vec<String>,
    pub stopped: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    pub object_path: String,
    pub model: Option<String>,
    /// None means the drive's SMART readings are unknown.
    pub smart: Option<SmartReadings>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartReadings {
    pub updated_ms: u64,
    /// Pending and reallocated sectors as reported by UDisks for ATA.
    pub bad_sectors: Option<u64>,
    /// Unrecovered NVMe media and data integrity errors.
    pub media_errors: Option<u64>,
    pub wear_percent_used: Option<u64>,
    pub temperature_kelvin: Option<f64>,
    pub power_on_hours: Option<f64>,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    Io(io::Error),
    UDisks(String),
    InvalidReply(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::Io(error) => write!(f, "could not execute busctl: {error}"),
            Self::UDisks(message) => write!(f, "UDisks query failed: {message}"),
            Self::InvalidReply(method) => write!(f, "invalid UDisks reply to {method}"),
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

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut response = Response::default();
    clean_temp_files(ctx, &mut response);

    let path = ctx
        .setting("busctl_path")
        .unwrap_or_else(|| "/usr/bin/busctl".into());
    if !Path::new(&path).is_absolute() || path.contains('\0') {
        return Err(Error::InvalidSetting {
            name: "busctl_path",
            value: path,
        });
    }
    match request {
        Request::Read => udisks::read(Path::new(&path), ctx, &mut response)?,
    }
    response.stopped = ctx.stopping();
    Ok(response)
}

fn warn(ctx: &mut dyn Ctx<Response>, response: &mut Response, message: String) {
    ctx.log(Level::Yellow, &message);
    response.warnings.push(message);
}

fn clean_temp_files(ctx: &mut dyn Ctx<Response>, response: &mut Response) {
    let now = SystemTime::now();
    let mut folders = vec![ctx.data_dir().to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                warn(
                    ctx,
                    response,
                    format!("Cannot scan {}: {error}", folder.display()),
                );
                continue;
            }
        };
        for entry in entries {
            if ctx.stopping() {
                return;
            }
            ctx.progress();
            let result = (|| -> io::Result<()> {
                let entry = entry?;
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    folders.push(entry.path());
                }
                let name = entry.file_name();
                let is_temp = name
                    .to_str()
                    .and_then(|name| name.strip_prefix('.'))
                    .and_then(|name| name.split_once(".tmp-"))
                    .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
                if kind.is_file()
                    && is_temp
                    && now
                        .duration_since(entry.metadata()?.modified()?)
                        .is_ok_and(|age| age > Duration::from_secs(3_600))
                {
                    match fs::remove_file(entry.path()) {
                        Ok(()) => ctx.log(
                            Level::Info,
                            &format!("Removed old temp file {}", entry.path().display()),
                        ),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
                Ok(())
            })();
            if let Err(error) = result {
                warn(
                    ctx,
                    response,
                    format!("Cannot clean temp files in {}: {error}", folder.display()),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;

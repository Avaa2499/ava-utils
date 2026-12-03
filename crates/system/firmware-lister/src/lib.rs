//! Read installed firmware versions and available updates from fwupd.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, SystemTime};

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    List,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub devices: Vec<Device>,
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub version: String,
    /// Versions that fwupd reports as available for this device.
    pub update_versions: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting(String),
    Io(io::Error),
    ClientFailed {
        query: &'static str,
        status: ExitStatus,
        message: String,
    },
    InvalidJson(serde_json::Error),
    MissingDevices(&'static str),
    Stopped,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting(value) => write!(f, "invalid fwupdmgr_path: {value:?}"),
            Self::Io(error) => error.fmt(f),
            Self::ClientFailed {
                query,
                status,
                message,
            } => write!(f, "fwupdmgr {query} failed ({status}): {message}"),
            Self::InvalidJson(error) => write!(f, "invalid fwupd JSON: {error}"),
            Self::MissingDevices(query) => {
                write!(f, "fwupdmgr {query} did not return a Devices array")
            }
            Self::Stopped => f.write_str("firmware listing stopped"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::InvalidJson(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

const INVENTORY: &str = "get-devices";
const UPDATES: &str = "get-updates";

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    clean_temp_files(ctx)?;
    let client = ctx
        .setting("fwupdmgr_path")
        .unwrap_or_else(|| "/usr/bin/fwupdmgr".into());
    if !Path::new(&client).is_absolute() || client.contains('\0') {
        return Err(Error::InvalidSetting(client));
    }

    match request {
        Request::List => list(Path::new(&client), ctx),
    }
}

fn list(client: &Path, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut devices = BTreeMap::new();
    let mut warnings = Vec::new();
    for (index, entry) in query(client, INVENTORY, ctx)?.into_iter().enumerate() {
        check_stopping(ctx)?;
        ctx.progress();
        let flags = match entry.get("Flags") {
            None if entry.is_object() => continue,
            Some(Value::Array(flags)) if flags.iter().all(Value::is_string) => flags,
            _ => {
                warn(
                    ctx,
                    &mut warnings,
                    format!("Invalid flags for device entry {index}"),
                );
                continue;
            }
        };
        if !flags.iter().any(|flag| flag.as_str() == Some("updatable")) {
            continue;
        }
        let (Some(id), Some(name), Some(version)) = (
            field(&entry, "DeviceId"),
            field(&entry, "Name"),
            field(&entry, "Version"),
        ) else {
            warn(
                ctx,
                &mut warnings,
                format!("Missing ID, name, or version for device entry {index}"),
            );
            continue;
        };
        devices.insert(
            id.to_owned(),
            Device {
                id: id.into(),
                name: name.into(),
                version: version.into(),
                update_versions: Vec::new(),
            },
        );
    }

    if !devices.is_empty() {
        for (index, entry) in query(client, UPDATES, ctx)?.into_iter().enumerate() {
            check_stopping(ctx)?;
            ctx.progress();
            let Some(id) = field(&entry, "DeviceId") else {
                warn(
                    ctx,
                    &mut warnings,
                    format!("Missing device ID for update entry {index}"),
                );
                continue;
            };
            let Some(device) = devices.get_mut(id) else {
                continue;
            };
            match entry.get("Releases") {
                None => {}
                Some(Value::Array(releases)) => {
                    for release in releases {
                        check_stopping(ctx)?;
                        ctx.progress();
                        match field(release, "Version") {
                            Some(version) => device.update_versions.push(version.into()),
                            None => warn(
                                ctx,
                                &mut warnings,
                                format!("Missing update version for {id}"),
                            ),
                        }
                    }
                }
                Some(_) => warn(ctx, &mut warnings, format!("Invalid releases for {id}")),
            }
        }
    }
    Ok(Response {
        devices: devices.into_values().collect(),
        warnings,
    })
}

fn query(
    client: &Path,
    query: &'static str,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<Value>, Error> {
    check_stopping(ctx)?;
    let output = Command::new(client)
        .args(["--json", "--no-metadata-check", query])
        .stdin(Stdio::null())
        .output()?;
    ctx.progress();
    check_stopping(ctx)?;
    if output.status.code() == Some(2) {
        return Ok(Vec::new());
    }
    if !output.status.success() {
        return Err(Error::ClientFailed {
            query,
            status: output.status,
            message: String::from_utf8_lossy(&output.stderr).trim().into(),
        });
    }
    let mut json: Value = serde_json::from_slice(&output.stdout).map_err(Error::InvalidJson)?;
    match json.get_mut("Devices").map(Value::take) {
        Some(Value::Array(devices)) => Ok(devices),
        _ => Err(Error::MissingDevices(query)),
    }
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value
        .get(name)?
        .as_str()
        .filter(|text| !text.trim().is_empty())
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, message: String) {
    ctx.log(Level::Yellow, &message);
    warnings.push(message);
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        Err(Error::Stopped)
    } else {
        Ok(())
    }
}

fn clean_temp_files(ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    let now = SystemTime::now();
    for entry in fs::read_dir(ctx.data_dir())? {
        check_stopping(ctx)?;
        ctx.progress();
        let entry = entry?;
        let name = entry.file_name();
        let is_temp = name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        if !is_temp {
            continue;
        }
        let metadata = match fs::symlink_metadata(entry.path()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if metadata.is_file()
            && now
                .duration_since(metadata.modified()?)
                .is_ok_and(|age| age > Duration::from_secs(3_600))
        {
            match fs::remove_file(entry.path()) {
                Ok(()) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests;

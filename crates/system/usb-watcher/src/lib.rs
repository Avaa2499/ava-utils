//! Report Linux USB hotplug events without polling devices.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod monitor;
mod storage;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Watch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    PluggedIn,
    Removed,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbEvent {
    pub action: Action,
    pub device_path: PathBuf,
    pub name: String,
    pub size_bytes: Option<u64>,
    pub mount_paths: Vec<PathBuf>,
    pub time_ms: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Event(UsbEvent),
    Stopped { warnings: Vec<String> },
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => {
                write!(
                    f,
                    "invalid setting {name} = {value:?}: expected an absolute path"
                )
            }
            Self::Io(error) => write!(f, "USB watcher: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::InvalidSetting { .. } => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

struct Settings {
    udevadm: PathBuf,
    sysfs: PathBuf,
    mountinfo: PathBuf,
}

impl Settings {
    fn read(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        fn path(
            ctx: &dyn Ctx<Response>,
            name: &'static str,
            default: &str,
        ) -> Result<PathBuf, Error> {
            let value = ctx.setting(name).unwrap_or_else(|| default.into());
            let path = PathBuf::from(&value);
            if !path.is_absolute() || value.contains('\0') {
                return Err(Error::InvalidSetting { name, value });
            }
            Ok(path)
        }

        Ok(Self {
            udevadm: path(ctx, "udevadm_path", "/usr/bin/udevadm")?,
            sysfs: path(ctx, "sysfs_root", "/sys")?,
            mountinfo: path(ctx, "mountinfo_path", "/proc/self/mountinfo")?,
        })
    }
}

struct Device {
    name: String,
    storage: storage::Storage,
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut warnings = Vec::new();
    clean_temp_files(ctx, &mut warnings);
    let settings = Settings::read(ctx)?;
    match request {
        Request::Watch => watch(&settings, ctx, warnings),
    }
}

fn watch(
    settings: &Settings,
    ctx: &mut dyn Ctx<Response>,
    mut warnings: Vec<String>,
) -> Result<Response, Error> {
    if ctx.stopping() {
        return Ok(Response::Stopped { warnings });
    }

    let mut monitor = monitor::Monitor::start(&settings.udevadm)?;
    let mut devices = HashMap::<PathBuf, Device>::new();
    while !ctx.stopping() {
        let Some(properties) = monitor.next(ctx)? else {
            break;
        };
        ctx.progress();
        let Some((action, path)) = event_header(&properties, ctx, &mut warnings) else {
            continue;
        };
        let sys_path = settings
            .sysfs
            .join(path.strip_prefix("/").map_err(io::Error::other)?);
        let cached = match action {
            Action::PluggedIn => None,
            Action::Removed => devices.remove(&path),
        };
        let device = cached.unwrap_or_else(|| Device {
            name: device_name(&properties, &sys_path, &path, action, ctx, &mut warnings),
            storage: if action == Action::PluggedIn {
                storage::scan(&sys_path, &settings.sysfs, ctx, &mut warnings)
            } else {
                storage::Storage::default()
            },
        });
        let mount_paths = device
            .storage
            .mount_paths(&settings.mountinfo, ctx, &mut warnings);
        if ctx.stopping() {
            break;
        }
        let time_ms = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_millis(),
        )
        .map_err(io::Error::other)?;
        ctx.log(Level::Info, &format!("USB {action:?}: {}", path.display()));
        let event = UsbEvent {
            action,
            device_path: path.clone(),
            name: device.name.clone(),
            size_bytes: device.storage.size_bytes,
            mount_paths,
            time_ms,
            warnings: std::mem::take(&mut warnings),
        };
        if action == Action::PluggedIn {
            devices.insert(path, device);
        }
        ctx.emit(Response::Event(event));
    }
    Ok(Response::Stopped { warnings })
}

fn event_header(
    properties: &BTreeMap<String, String>,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Option<(Action, PathBuf)> {
    let property = |key: &str| properties.get(key).map(String::as_str);
    if property("SUBSYSTEM") != Some("usb") || property("DEVTYPE") != Some("usb_device") {
        return None;
    }
    let action = match property("ACTION") {
        Some("add") => Action::PluggedIn,
        Some("remove") => Action::Removed,
        _ => return None,
    };
    if let Some(path) = property("DEVPATH").map(Path::new)
        && path.starts_with("/devices")
        && path != Path::new("/devices")
        && !path.components().any(|part| part == Component::ParentDir)
    {
        return Some((action, path.into()));
    }
    warn(
        ctx,
        warnings,
        "Skipped USB event with invalid DEVPATH".into(),
    );
    None
}

fn device_name(
    properties: &BTreeMap<String, String>,
    sys_path: &Path,
    device_path: &Path,
    action: Action,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> String {
    if action == Action::PluggedIn {
        let product = sys_path.join("product");
        ctx.progress();
        match fs::read_to_string(&product) {
            Ok(name) if !name.trim().is_empty() => return name.trim().into(),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => warn(
                ctx,
                warnings,
                format!("Cannot read {}: {error}", product.display()),
            ),
        }
    }
    for key in ["ID_MODEL_FROM_DATABASE", "ID_MODEL", "PRODUCT"] {
        if let Some(value) = properties.get(key).filter(|value| !value.is_empty()) {
            return value.clone();
        }
    }
    device_path.file_name().map_or_else(
        || device_path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, message: String) {
    ctx.log(Level::Yellow, &message);
    warnings.push(message);
}

fn clean_temp_files(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>) {
    let now = SystemTime::now();
    let folder = ctx.data_dir().to_path_buf();
    let result = (|| -> io::Result<()> {
        for entry in fs::read_dir(&folder)? {
            ctx.progress();
            let result = (|| -> io::Result<()> {
                let entry = entry?;
                let name = entry.file_name();
                let bytes = name.as_bytes();
                let is_temp = bytes.first() == Some(&b'.')
                    && bytes.windows(5).enumerate().any(|(index, part)| {
                        index > 1 && index + 5 < bytes.len() && part == b".tmp-"
                    });
                if is_temp
                    && entry.file_type()?.is_file()
                    && now
                        .duration_since(entry.metadata()?.modified()?)
                        .is_ok_and(|age| age > Duration::from_secs(3600))
                {
                    match fs::remove_file(entry.path()) {
                        Ok(()) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
                Ok(())
            })();
            if let Err(error) = result {
                warn(ctx, warnings, format!("Cannot clean temp file: {error}"));
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        warn(
            ctx,
            warnings,
            format!("Cannot read {}: {error}", folder.display()),
        );
    }
}

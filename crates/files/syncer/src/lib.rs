//! Control Syncthing through its local API: folders, devices, sync status and conflicts.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};
use ureq::http::Uri;

mod api;
#[cfg(test)]
mod tests;

use api::{Api, Method, encode};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    List,
    Status {
        folder: Option<String>,
    },
    Conflicts {
        folder: Option<String>,
    },
    AddFolder {
        id: String,
        path: String,
        label: Option<String>,
        devices: Vec<String>,
    },
    RemoveFolder {
        id: String,
    },
    AddDevice {
        id: String,
        name: String,
    },
    RemoveDevice {
        id: String,
    },
    Share {
        folder: String,
        device: String,
    },
    Unshare {
        folder: String,
        device: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderInfo {
    pub id: String,
    pub label: String,
    pub path: String,
    pub devices: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceState {
    pub id: String,
    pub name: String,
    pub connected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderStatus {
    pub id: String,
    pub label: String,
    pub path: String,
    pub state: String,
    pub in_sync: bool,
    pub completion_percent: u8,
    pub global_bytes: u64,
    pub in_sync_bytes: u64,
    pub need_bytes: u64,
    pub need_files: u64,
    pub errors: u64,
    pub devices: Vec<DeviceState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub folder: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Listed {
        folders: Vec<FolderInfo>,
        devices: Vec<DeviceInfo>,
    },
    Status {
        folders: Vec<FolderStatus>,
        warnings: Vec<String>,
    },
    Conflicts {
        conflicts: Vec<Conflict>,
        warnings: Vec<String>,
    },
    FolderAdded {
        id: String,
    },
    FolderRemoved {
        id: String,
    },
    DeviceAdded {
        id: String,
    },
    DeviceRemoved {
        id: String,
    },
    Shared {
        folder: String,
        device: String,
    },
    Unshared {
        folder: String,
        device: String,
    },
}

#[derive(Debug)]
pub enum Error {
    InvalidArgument(String),
    InvalidSetting { name: &'static str, value: String },
    AlreadyExists(String),
    NotFound(String),
    Key(String),
    Http(Box<ureq::Error>),
    Status(u16, String),
    InvalidReply(&'static str),
    InvalidRecord,
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgument(text) => write!(f, "invalid argument: {text}"),
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::AlreadyExists(what) => write!(f, "{what} already exists"),
            Self::NotFound(what) => write!(f, "{what} does not exist"),
            Self::Key(text) => write!(f, "cannot get the Syncthing API key: {text}"),
            Self::Http(error) => write!(f, "Syncthing API request failed: {error}"),
            Self::Status(code, text) => write!(f, "Syncthing API answered {code}: {text}"),
            Self::InvalidReply(what) => write!(f, "unexpected Syncthing API reply: {what}"),
            Self::InvalidRecord => f.write_str("invalid syncer job record"),
            Self::Stopped => f.write_str("stopped before finishing"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Http(error) => Some(error.as_ref()),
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

pub(crate) struct Settings {
    api_url: String,
    key_command: String,
    timeout: Duration,
    retention: Duration,
}

impl Settings {
    fn read(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        let get = |name: &str, default: &str| ctx.setting(name).unwrap_or_else(|| default.into());
        let url = get("api_url", "http://127.0.0.1:8384");
        let api_url = web_base(&url).ok_or(Error::InvalidSetting {
            name: "api_url",
            value: url,
        })?;
        let key_command = get(
            "api_key_command",
            "secret-tool lookup application syncthing",
        );
        if key_command.split_whitespace().next().is_none() || key_command.contains('\0') {
            return Err(Error::InvalidSetting {
                name: "api_key_command",
                value: key_command,
            });
        }
        let seconds = get("request_timeout_seconds", "15");
        let timeout = seconds
            .parse::<u64>()
            .ok()
            .filter(|seconds| *seconds > 0)
            .map(Duration::from_secs)
            .ok_or(Error::InvalidSetting {
                name: "request_timeout_seconds",
                value: seconds,
            })?;
        let days = get("job_memory_days", "7");
        let retention = days
            .parse::<u64>()
            .ok()
            .and_then(|days| days.checked_mul(86_400))
            .map(Duration::from_secs)
            .ok_or(Error::InvalidSetting {
                name: "job_memory_days",
                value: days,
            })?;
        Ok(Self {
            api_url,
            key_command,
            timeout,
            retention,
        })
    }
}

fn web_base(value: &str) -> Option<String> {
    let uri: Uri = value.parse().ok()?;
    let authority = uri.authority()?;
    let host = uri.host()?;
    if host.is_empty()
        || authority.as_str().contains('@')
        || !matches!(uri.scheme_str(), Some("http" | "https"))
        || !matches!(uri.path(), "" | "/")
        || uri.query().is_some()
        || value.contains('#')
    {
        return None;
    }
    Some(format!("{}://{}", uri.scheme_str()?, authority))
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let settings = Settings::read(ctx)?;
    let data = ctx.data_dir().to_path_buf();
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs)?;
    clean_temp(&data, ctx)?;
    clean_temp(&jobs, ctx)?;
    prune_records(&jobs, settings.retention)?;

    match request {
        Request::List => {
            let api = Api::connect(&settings)?;
            let (folders, devices) = (folders(&api)?, devices(&api)?);
            ctx.progress();
            Ok(Response::Listed {
                folders: folders.iter().map(folder_info).collect::<Result<_, _>>()?,
                devices: devices.iter().map(device_info).collect::<Result<_, _>>()?,
            })
        }
        Request::Status { folder } => status(&Api::connect(&settings)?, folder, ctx),
        Request::Conflicts { folder } => conflicts(&Api::connect(&settings)?, folder, ctx),
        change => {
            let lock = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(jobs.join(".lock"))?;
            lock.lock()?;
            let key = record_key(ctx.job_id());
            if let Some(response) = read_record(&jobs, &key)? {
                return Ok(response);
            }
            let api = Api::connect(&settings)?;
            let response = apply(&api, change, ctx)?;
            atomic_write(
                &jobs.join(&key),
                &serde_json::to_vec(&response).map_err(invalid)?,
            )?;
            File::open(&jobs)?.sync_all()?;
            Ok(response)
        }
    }
}

fn invalid(_: serde_json::Error) -> Error {
    Error::InvalidRecord
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn list(api: &Api, path: &str) -> Result<Vec<Value>, Error> {
    match api.get(path)? {
        Value::Array(items) => Ok(items),
        _ => Err(Error::InvalidReply("expected a list")),
    }
}

fn folders(api: &Api) -> Result<Vec<Value>, Error> {
    list(api, "/rest/config/folders")
}

fn devices(api: &Api) -> Result<Vec<Value>, Error> {
    list(api, "/rest/config/devices")
}

fn text<'a>(value: &'a Value, field: &'static str) -> Result<&'a str, Error> {
    value[field]
        .as_str()
        .ok_or(Error::InvalidReply("missing text field"))
}

fn optional_text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

fn folder_devices(folder: &Value) -> Vec<String> {
    folder["devices"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["deviceID"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn folder_info(folder: &Value) -> Result<FolderInfo, Error> {
    Ok(FolderInfo {
        id: text(folder, "id")?.into(),
        label: optional_text(folder, "label").into(),
        path: optional_text(folder, "path").into(),
        devices: folder_devices(folder),
    })
}

fn device_info(device: &Value) -> Result<DeviceInfo, Error> {
    Ok(DeviceInfo {
        id: text(device, "deviceID")?.into(),
        name: optional_text(device, "name").into(),
    })
}

fn find_folder(all: Vec<Value>, id: &str) -> Result<Value, Error> {
    all.into_iter()
        .find(|folder| folder["id"].as_str() == Some(id))
        .ok_or_else(|| Error::NotFound(format!("folder {id:?}")))
}

fn has_device(all: &[Value], id: &str) -> bool {
    all.iter()
        .any(|device| device["deviceID"].as_str() == Some(id))
}

fn require_device(all: &[Value], id: &str) -> Result<(), Error> {
    if has_device(all, id) {
        Ok(())
    } else {
        Err(Error::NotFound(format!("device {id}")))
    }
}

fn status(api: &Api, only: Option<String>, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut all = folders(api)?;
    let devices = devices(api)?;
    if let Some(id) = &only {
        all = vec![find_folder(all, id)?];
    }
    let connections = api.get("/rest/system/connections")?;
    let names: HashMap<&str, &str> = devices
        .iter()
        .filter_map(|device| Some((device["deviceID"].as_str()?, optional_text(device, "name"))))
        .collect();
    let mut result = Vec::new();
    let mut warnings = Vec::new();
    for folder in &all {
        check_stopping(ctx)?;
        let info = folder_info(folder)?;
        let reply = api.get(&format!("/rest/db/status?folder={}", encode(&info.id)));
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) if only.is_none() => {
                let message = format!("Cannot read status of folder {:?}: {error}", info.id);
                ctx.log(Level::Yellow, &message);
                warnings.push(message);
                ctx.progress();
                continue;
            }
            Err(error) => return Err(error),
        };
        let number = |field: &str| reply[field].as_u64().unwrap_or(0);
        let (global, synced) = (number("globalBytes"), number("inSyncBytes"));
        let (need_bytes, need_files) = (number("needBytes"), number("needFiles"));
        let errors = number("errors") + number("pullErrors");
        let state = optional_text(&reply, "state").to_owned();
        let percent = if global == 0 {
            100
        } else {
            (u128::from(synced) * 100 / u128::from(global)).min(100) as u8
        };
        result.push(FolderStatus {
            in_sync: state == "idle" && need_bytes == 0 && need_files == 0 && errors == 0,
            completion_percent: percent,
            id: info.id,
            label: info.label,
            path: info.path,
            state,
            global_bytes: global,
            in_sync_bytes: synced,
            need_bytes,
            need_files,
            errors,
            devices: info
                .devices
                .iter()
                .map(|id| DeviceState {
                    name: names.get(id.as_str()).copied().unwrap_or_default().into(),
                    connected: connections["connections"][id.as_str()]["connected"]
                        .as_bool()
                        .unwrap_or(false),
                    id: id.clone(),
                })
                .collect(),
        });
        ctx.progress();
    }
    Ok(Response::Status {
        folders: result,
        warnings,
    })
}

fn conflicts(
    api: &Api,
    only: Option<String>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let mut all = folders(api)?;
    if let Some(id) = &only {
        all = vec![find_folder(all, id)?];
    }
    let mut found = Vec::new();
    let mut warnings = Vec::new();
    for folder in &all {
        let info = folder_info(folder)?;
        let Some(root) = expand(&info.path) else {
            let message = format!(
                "Cannot find folder {:?} on disk: path {:?}",
                info.id, info.path
            );
            ctx.log(Level::Yellow, &message);
            warnings.push(message);
            continue;
        };
        walk(&info.id, &root, &mut found, &mut warnings, ctx)?;
    }
    found.sort_by(|a, b| (&a.folder, &a.path).cmp(&(&b.folder, &b.path)));
    Ok(Response::Conflicts {
        conflicts: found,
        warnings,
    })
}

fn expand(path: &str) -> Option<PathBuf> {
    if path == "~" || path.starts_with("~/") {
        let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
        return Some(Path::new(&home).join(path.trim_start_matches('~').trim_start_matches('/')));
    }
    let path = PathBuf::from(path);
    path.is_absolute().then_some(path)
}

fn walk(
    folder: &str,
    root: &Path,
    found: &mut Vec<Conflict>,
    warnings: &mut Vec<String>,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        check_stopping(ctx)?;
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                let message = format!("Cannot read {}: {error}", dir.display());
                ctx.log(Level::Yellow, &message);
                warnings.push(message);
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    let message = format!("Cannot read an entry of {}: {error}", dir.display());
                    ctx.log(Level::Yellow, &message);
                    warnings.push(message);
                    continue;
                }
            };
            ctx.progress();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if name != ".stfolder" && name != ".stversions" {
                    pending.push(entry.path());
                }
            } else if name.contains(".sync-conflict-") {
                found.push(Conflict {
                    folder: folder.into(),
                    path: entry.path().to_string_lossy().into_owned(),
                });
            }
        }
    }
    Ok(())
}

fn valid_device_id(id: &str) -> Result<String, Error> {
    let id = id.to_ascii_uppercase();
    let groups: Vec<&str> = id.split('-').collect();
    if groups.len() == 8
        && groups.iter().all(|group| {
            group.len() == 7
                && group
                    .bytes()
                    .all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'))
        })
    {
        Ok(id)
    } else {
        Err(Error::InvalidArgument(format!("device id {id:?}")))
    }
}

fn valid_text(what: &str, value: &str) -> Result<(), Error> {
    if value.is_empty() || value.len() > 255 || value.chars().any(char::is_control) {
        return Err(Error::InvalidArgument(format!("{what} {value:?}")));
    }
    Ok(())
}

fn valid_path(path: &str) -> Result<(), Error> {
    valid_text("path", path)?;
    if path == "~" || path.starts_with("~/") || Path::new(path).is_absolute() {
        Ok(())
    } else {
        Err(Error::InvalidArgument(format!(
            "path {path:?} must be absolute or start with ~/"
        )))
    }
}

fn apply(api: &Api, request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    check_stopping(ctx)?;
    let response = match request {
        Request::AddFolder {
            id,
            path,
            label,
            devices: wanted,
        } => {
            valid_text("folder id", &id)?;
            valid_path(&path)?;
            if let Some(label) = &label {
                valid_text("label", label)?;
            }
            let mut ids = Vec::new();
            for device in &wanted {
                let device = valid_device_id(device)?;
                if !ids.contains(&device) {
                    ids.push(device);
                }
            }
            if folders(api)?
                .iter()
                .any(|folder| folder["id"].as_str() == Some(&id))
            {
                return Err(Error::AlreadyExists(format!("folder {id:?}")));
            }
            let known = devices(api)?;
            for device in &ids {
                require_device(&known, device)?;
            }
            let mut body = api.get("/rest/config/defaults/folder")?;
            let object = body
                .as_object_mut()
                .ok_or(Error::InvalidReply("folder defaults"))?;
            object.insert("id".into(), json!(id));
            object.insert("label".into(), json!(label.as_deref().unwrap_or(&id)));
            object.insert("path".into(), json!(path));
            object.insert(
                "devices".into(),
                Value::Array(ids.iter().map(|d| json!({ "deviceID": d })).collect()),
            );
            api.call(Method::Post, "/rest/config/folders", Some(&body))?;
            ctx.log(Level::Info, &format!("Added folder {id:?} at {path:?}"));
            Response::FolderAdded { id }
        }
        Request::RemoveFolder { id } => {
            valid_text("folder id", &id)?;
            find_folder(folders(api)?, &id)?;
            api.call(
                Method::Delete,
                &format!("/rest/config/folders/{}", encode(&id)),
                None,
            )?;
            ctx.log(Level::Info, &format!("Removed folder {id:?}"));
            Response::FolderRemoved { id }
        }
        Request::AddDevice { id, name } => {
            let id = valid_device_id(&id)?;
            valid_text("device name", &name)?;
            if has_device(&devices(api)?, &id) {
                return Err(Error::AlreadyExists(format!("device {id}")));
            }
            let mut body = api.get("/rest/config/defaults/device")?;
            let object = body
                .as_object_mut()
                .ok_or(Error::InvalidReply("device defaults"))?;
            object.insert("deviceID".into(), json!(id));
            object.insert("name".into(), json!(name));
            api.call(Method::Post, "/rest/config/devices", Some(&body))?;
            ctx.log(Level::Info, &format!("Added device {id} ({name:?})"));
            Response::DeviceAdded { id }
        }
        Request::RemoveDevice { id } => {
            let id = valid_device_id(&id)?;
            require_device(&devices(api)?, &id)?;
            api.call(
                Method::Delete,
                &format!("/rest/config/devices/{}", encode(&id)),
                None,
            )?;
            ctx.log(Level::Info, &format!("Removed device {id}"));
            Response::DeviceRemoved { id }
        }
        Request::Share { folder, device } => {
            let device = valid_device_id(&device)?;
            let current = find_folder(folders(api)?, &folder)?;
            require_device(&devices(api)?, &device)?;
            let mut list = current["devices"].as_array().cloned().unwrap_or_default();
            if !folder_devices(&current).contains(&device) {
                list.push(json!({ "deviceID": device }));
                patch_devices(api, &folder, list)?;
                ctx.log(
                    Level::Info,
                    &format!("Shared folder {folder:?} with {device}"),
                );
            }
            Response::Shared { folder, device }
        }
        Request::Unshare { folder, device } => {
            let device = valid_device_id(&device)?;
            let current = find_folder(folders(api)?, &folder)?;
            if folder_devices(&current).contains(&device) {
                let list: Vec<Value> = current["devices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| item["deviceID"].as_str() != Some(&device))
                    .cloned()
                    .collect();
                patch_devices(api, &folder, list)?;
                ctx.log(
                    Level::Info,
                    &format!("Stopped sharing {folder:?} with {device}"),
                );
            }
            Response::Unshared { folder, device }
        }
        Request::List | Request::Status { .. } | Request::Conflicts { .. } => {
            return Err(Error::InvalidArgument("not a change".into()));
        }
    };
    ctx.progress();
    Ok(response)
}

fn patch_devices(api: &Api, folder: &str, list: Vec<Value>) -> Result<(), Error> {
    api.call(
        Method::Patch,
        &format!("/rest/config/folders/{}", encode(folder)),
        Some(&json!({ "devices": list })),
    )?;
    Ok(())
}

fn record_key(id: &str) -> String {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

fn is_record(name: &str) -> bool {
    name.strip_prefix("job-").is_some_and(|hex| {
        !hex.is_empty()
            && hex.len().is_multiple_of(2)
            && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn read_record(jobs: &Path, key: &str) -> Result<Option<Response>, Error> {
    match fs::read(jobs.join(key)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| Error::InvalidRecord),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.split_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

fn old_files(
    folder: &Path,
    age: Duration,
    matches: impl Fn(&str) -> bool,
    mut removed: impl FnMut(&str),
) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|name| matches(name)) else {
            continue;
        };
        if !entry.file_type()?.is_file() {
            continue;
        }
        let modified = entry.metadata()?.modified()?;
        if now
            .duration_since(modified)
            .is_ok_and(|elapsed| elapsed > age)
        {
            match fs::remove_file(entry.path()) {
                Ok(()) => removed(name),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

fn clean_temp(folder: &Path, ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    let mut names = Vec::new();
    old_files(folder, Duration::from_secs(3_600), is_temp, |name| {
        names.push(name.to_owned());
    })?;
    for name in names {
        ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
    }
    Ok(())
}

fn prune_records(jobs: &Path, retention: Duration) -> io::Result<()> {
    old_files(jobs, retention, is_record, |_| {})
}

fn atomic_write(target: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid file name"))?;
    loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = target.with_file_name(format!(".{name}.tmp-{}-{sequence}", std::process::id()));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        let result = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&temp, target));
        if let Err(error) = result {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        return Ok(());
    }
}

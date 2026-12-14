//! Control Syncthing through its local API: folders, devices, sync status and conflicts.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::net::IpAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};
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
    pub has_everything: Option<bool>,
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
    pub need_total_items: u64,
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
        local_device_id: String,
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
    Status(u16),
    InsecureUrl,
    JobMismatch,
    LegacyJob,
    ChangedSinceIntent,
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
            Self::Status(code) => write!(f, "Syncthing API answered HTTP {code}"),
            Self::InsecureUrl => {
                f.write_str("setting api_url requires HTTPS for non-loopback hosts")
            }
            Self::JobMismatch => {
                f.write_str("syncer job ID already belongs to a different request")
            }
            Self::LegacyJob => f.write_str("old syncer job record has no request to verify"),
            Self::ChangedSinceIntent => f.write_str(
                "Syncthing config or API address changed since syncer saved the job intent",
            ),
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
        let api_url = web_base(&url)?;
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
            .filter(|timeout| {
                // The HTTP client builds its deadline after settings are read.
                timeout
                    .checked_mul(2)
                    .and_then(|margin| Instant::now().checked_add(margin))
                    .is_some()
            })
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

fn web_base(value: &str) -> Result<String, Error> {
    let invalid = || Error::InvalidSetting {
        name: "api_url",
        value: "<invalid URL>".into(),
    };
    let uri: Uri = value.parse().map_err(|_| invalid())?;
    let authority = uri.authority().ok_or_else(invalid)?;
    let host = uri.host().ok_or_else(invalid)?;
    let scheme = uri.scheme_str().ok_or_else(invalid)?;
    if host.is_empty()
        || authority.as_str().contains('@')
        || !matches!(scheme, "http" | "https")
        || !matches!(uri.path(), "" | "/")
        || uri.query().is_some()
        || value.contains('#')
    {
        return Err(invalid());
    }
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if scheme == "http"
        && !host
            .strip_suffix('.')
            .unwrap_or(host)
            .eq_ignore_ascii_case("localhost")
        && !host
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
    {
        return Err(Error::InsecureUrl);
    }
    Ok(format!("{scheme}://{authority}"))
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let settings = Settings::read(ctx)?;
    let data = ctx.data_dir().to_path_buf();
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs)?;
    clean_temp(&data, ctx)?;
    let writing = !matches!(
        request,
        Request::List | Request::Status { .. } | Request::Conflicts { .. }
    );
    let job_lock = lock_jobs(&jobs, ctx, writing)?;
    if job_lock.is_some() {
        clean_temp(&jobs, ctx)?;
        prune_records(&jobs, settings.retention)?;
    }
    let job_lock = if writing {
        job_lock
    } else {
        drop(job_lock);
        if read_record::<Job>(&jobs.join(record_key(ctx.job_id())))?.is_some() {
            return Err(Error::JobMismatch);
        }
        legacy_record(&jobs, ctx.job_id(), &request)?;
        None
    };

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
            let _lock = job_lock;
            run_change(change, &settings, &jobs, ctx)
        }
    }
}

fn lock_jobs(jobs: &Path, ctx: &dyn Ctx<Response>, writing: bool) -> Result<Option<File>, Error> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))?;
    loop {
        if writing {
            check_stopping(ctx)?;
        }
        match lock.try_lock() {
            Ok(()) => return Ok(Some(lock)),
            Err(TryLockError::WouldBlock) if !writing => return Ok(None),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

fn run_change(
    request: Request,
    settings: &Settings,
    jobs: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Response, Error> {
    let path = jobs.join(record_key(ctx.job_id()));
    let saved = read_record::<Job>(&path)?;
    let (api, plan, retry) = if let Some(job) = saved {
        if job.request != request {
            return Err(Error::JobMismatch);
        }
        match job.state {
            JobState::Done(response) => return Ok(response),
            JobState::Pending(plan) => {
                if plan.api_url != settings.api_url {
                    return Err(Error::ChangedSinceIntent);
                }
                (Api::connect(settings)?, plan, true)
            }
        }
    } else {
        if let Some(response) = legacy_record(jobs, ctx.job_id(), &request)? {
            return Ok(response);
        }
        let api = Api::connect(settings)?;
        let plan = plan_change(&api, &request, settings.api_url.clone())?;
        if plan.mutation.is_some() {
            File::open(jobs.parent().ok_or(Error::InvalidRecord)?)?.sync_all()?;
            save_record(&path, &request, JobState::Pending(plan.clone()))?;
        }
        (api, plan, false)
    };
    if let Some(change) = plan.mutation
        && (!retry || !change.already_applied(&api, &plan.response)?)
    {
        check_stopping(ctx)?;
        api.call(change.method, &change.path, change.body.as_ref())?;
        ctx.log(Level::Info, &plan.message);
    }
    let response = plan.response;
    save_record(&path, &request, JobState::Done(response.clone()))?;
    ctx.progress();
    Ok(response)
}

#[derive(Deserialize, Serialize)]
struct Job {
    request: Request,
    state: JobState,
}

#[derive(Deserialize, Serialize)]
enum JobState {
    Pending(Plan),
    Done(Response),
}

#[derive(Clone, Deserialize, Serialize)]
struct Plan {
    api_url: String,
    response: Response,
    message: String,
    mutation: Option<Mutation>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Mutation {
    method: Method,
    path: String,
    before: Option<Value>,
    body: Option<Value>,
}

impl Mutation {
    fn already_applied(&self, api: &Api, response: &Response) -> Result<bool, Error> {
        let (items, field, id) = match response {
            Response::FolderAdded { id } | Response::FolderRemoved { id } => {
                (folders(api)?, "id", id)
            }
            Response::DeviceAdded { id } | Response::DeviceRemoved { id } => {
                (devices(api)?, "deviceID", id)
            }
            Response::Shared { folder, .. } | Response::Unshared { folder, .. } => {
                (folders(api)?, "id", folder)
            }
            _ => return Err(Error::InvalidRecord),
        };
        let current = items.iter().find(|item| item[field].as_str() == Some(id));
        let matches = match self.method {
            Method::Post => current
                .zip(self.body.as_ref())
                .is_some_and(|(actual, wanted)| {
                    if field == "id" {
                        folder_matches(actual, wanted)
                    } else {
                        actual == wanted
                    }
                }),
            Method::Delete => current.is_none(),
            Method::Patch => current
                .zip(self.body.as_ref())
                .is_some_and(|(actual, wanted)| {
                    folder_members_match(&actual["devices"], &wanted["devices"])
                }),
            Method::Get => return Err(Error::InvalidRecord),
        };
        if matches {
            Ok(true)
        } else if current == self.before.as_ref() {
            Ok(false)
        } else {
            Err(Error::ChangedSinceIntent)
        }
    }
}

fn folder_matches(current: &Value, wanted: &Value) -> bool {
    let mut current = current.clone();
    let mut wanted = wanted.clone();
    let current_devices = current
        .as_object_mut()
        .and_then(|obj| obj.remove("devices"));
    let wanted_devices = wanted.as_object_mut().and_then(|obj| obj.remove("devices"));
    current == wanted
        && current_devices
            .zip(wanted_devices)
            .is_some_and(|(actual, wanted)| folder_members_match(&actual, &wanted))
}

fn folder_members_match(current: &Value, wanted: &Value) -> bool {
    fn members(value: &Value) -> Option<Vec<Value>> {
        let mut list = value.as_array()?.clone();
        for member in &mut list {
            let object = member.as_object_mut()?;
            // Syncthing supplies these zero values when it reads a new entry.
            for field in ["encryptionPassword", "introducedBy"] {
                if object.get(field).and_then(Value::as_str) == Some("") {
                    object.remove(field);
                }
            }
        }
        list.sort_by(|a, b| a["deviceID"].as_str().cmp(&b["deviceID"].as_str()));
        Some(list)
    }
    members(current)
        .zip(members(wanted))
        .is_some_and(|(a, b)| a == b)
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

fn local_device_id(api: &Api) -> Result<String, Error> {
    Ok(text(&api.get("/rest/system/status")?, "myID")?.into())
}

fn count(reply: &Value, field: &'static str) -> Result<u64, Error> {
    reply[field].as_u64().ok_or(Error::InvalidReply(field))
}

fn local_status(reply: &Value, info: FolderInfo) -> Result<FolderStatus, Error> {
    let state = text(reply, "state")?.to_owned();
    let global_bytes = count(reply, "globalBytes")?;
    let in_sync_bytes = count(reply, "inSyncBytes")?;
    let need_bytes = count(reply, "needBytes")?;
    let need_files = count(reply, "needFiles")?;
    let need_total_items = count(reply, "needTotalItems")?;
    let errors = count(reply, "pullErrors")?;
    let completion_percent = if global_bytes == 0 {
        100
    } else {
        (u128::from(in_sync_bytes) * 100 / u128::from(global_bytes)).min(100) as u8
    };
    Ok(FolderStatus {
        id: info.id,
        label: info.label,
        path: info.path,
        in_sync: state == "idle"
            && need_bytes == 0
            && need_files == 0
            && need_total_items == 0
            && errors == 0,
        state,
        completion_percent,
        global_bytes,
        in_sync_bytes,
        need_bytes,
        need_files,
        need_total_items,
        errors,
        devices: Vec::new(),
    })
}

fn peer_completion(api: &Api, folder: &str, device: &str) -> Result<Option<bool>, Error> {
    let reply = api.get(&format!(
        "/rest/db/completion?folder={}&device={}",
        encode(folder),
        encode(device)
    ))?;
    let need_bytes = count(&reply, "needBytes")?;
    let need_items = count(&reply, "needItems")?;
    let need_deletes = count(&reply, "needDeletes")?;
    match text(&reply, "remoteState")? {
        "valid" => Ok(Some(
            need_bytes == 0 && need_items == 0 && need_deletes == 0,
        )),
        "unknown" | "paused" | "notSharing" => Ok(None),
        _ => Err(Error::InvalidReply("remoteState")),
    }
}

fn status(api: &Api, only: Option<String>, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let mut all = folders(api)?;
    if let Some(id) = &only {
        all = vec![find_folder(all, id)?];
    }
    let local_device_id = local_device_id(api)?;
    let devices = devices(api)?;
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
        let path = format!("/rest/db/status?folder={}", encode(&info.id));
        let mut status = match api.get(&path).and_then(|reply| local_status(&reply, info)) {
            Ok(status) => status,
            Err(error) if only.is_none() => {
                let message = format!("Cannot read status of folder {:?}: {error}", folder["id"]);
                ctx.log(Level::Yellow, &message);
                warnings.push(message);
                ctx.progress();
                continue;
            }
            Err(error) => return Err(error),
        };
        for id in folder_devices(folder) {
            if id == local_device_id {
                continue;
            }
            check_stopping(ctx)?;
            let has_everything = match peer_completion(api, &status.id, &id) {
                Ok(value) => value,
                Err(error) => {
                    let message = format!(
                        "Cannot read completion of device {id} for folder {:?}: {error}",
                        status.id
                    );
                    ctx.log(Level::Yellow, &message);
                    warnings.push(message);
                    None
                }
            };
            status.devices.push(DeviceState {
                name: names.get(id.as_str()).copied().unwrap_or_default().into(),
                connected: connections["connections"][id.as_str()]["connected"]
                    .as_bool()
                    .unwrap_or(false),
                id,
                has_everything,
            });
        }
        result.push(status);
        ctx.progress();
    }
    Ok(Response::Status {
        local_device_id,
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
            } else if is_conflict(&name) {
                found.push(Conflict {
                    folder: folder.into(),
                    path: entry.path().to_string_lossy().into_owned(),
                });
            }
        }
    }
    Ok(())
}

fn is_conflict(name: &str) -> bool {
    let Some((_, suffix)) = name.rsplit_once(".sync-conflict-") else {
        return false;
    };
    let stamp = suffix.rsplit_once('.').map_or(suffix, |(stamp, _)| stamp);
    let mut parts = stamp.split('-');
    let digits = |part: Option<&str>, len| {
        part.is_some_and(|text| text.len() == len && text.bytes().all(|b| b.is_ascii_digit()))
    };
    digits(parts.next(), 8)
        && digits(parts.next(), 6)
        && parts.next().is_some_and(|id| {
            id.len() == 7 && id.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'))
        })
        && parts.next().is_none()
}

fn device_id(api: &Api, id: &str) -> Result<String, Error> {
    let reply = api.get(&format!("/rest/svc/deviceid?id={}", encode(id)))?;
    if reply["error"].is_string() || reply["id"].as_str() == Some("") {
        return Err(Error::InvalidArgument("invalid device ID".into()));
    }
    Ok(text(&reply, "id")?.into())
}

fn valid_text(what: &str, value: &str) -> Result<(), Error> {
    if value.is_empty() || value.len() > 255 || value.chars().any(char::is_control) {
        return Err(Error::InvalidArgument(format!("{what} {value:?}")));
    }
    Ok(())
}

fn valid_path(path: &str) -> Result<(), Error> {
    if path.chars().any(char::is_control) {
        return Err(Error::InvalidArgument(format!("path {path:?}")));
    }
    if path == "~" || path.starts_with("~/") || Path::new(path).is_absolute() {
        Ok(())
    } else {
        Err(Error::InvalidArgument(format!(
            "path {path:?} must be absolute or start with ~/"
        )))
    }
}

fn plan_change(api: &Api, request: &Request, api_url: String) -> Result<Plan, Error> {
    let post = |path: &str, body: Value| Mutation {
        method: Method::Post,
        path: path.into(),
        before: None,
        body: Some(body),
    };
    let delete = |path: String, before: Value| Mutation {
        method: Method::Delete,
        path,
        before: Some(before),
        body: None,
    };
    let (response, mutation, message) = match request.clone() {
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
            if folders(api)?
                .iter()
                .any(|folder| folder["id"].as_str() == Some(&id))
            {
                return Err(Error::AlreadyExists(format!("folder {id:?}")));
            }
            let known = devices(api)?;
            let mut body = api.get("/rest/config/defaults/folder")?;
            let object = body
                .as_object_mut()
                .ok_or(Error::InvalidReply("folder defaults"))?;
            let members = object
                .get_mut("devices")
                .and_then(Value::as_array_mut)
                .ok_or(Error::InvalidReply("folder default devices"))?;
            for device in &wanted {
                let id = device_id(api, device)?;
                require_device(&known, &id)?;
                if !members
                    .iter()
                    .any(|member| member["deviceID"].as_str() == Some(&id))
                {
                    members.push(json!({"deviceID": id}));
                }
            }
            object.insert("id".into(), json!(id));
            object.insert("label".into(), json!(label.as_deref().unwrap_or(&id)));
            object.insert("path".into(), json!(path));
            let message = format!("Added folder {id:?} at {path:?}");
            (
                Response::FolderAdded { id },
                Some(post("/rest/config/folders", body)),
                message,
            )
        }
        Request::RemoveFolder { id } => {
            valid_text("folder id", &id)?;
            let current = find_folder(folders(api)?, &id)?;
            let change = delete(format!("/rest/config/folders/{}", encode(&id)), current);
            let message = format!("Removed folder {id:?}");
            (Response::FolderRemoved { id }, Some(change), message)
        }
        Request::AddDevice { id, name } => {
            valid_text("device name", &name)?;
            let id = device_id(api, &id)?;
            if has_device(&devices(api)?, &id) {
                return Err(Error::AlreadyExists(format!("device {id}")));
            }
            let mut body = api.get("/rest/config/defaults/device")?;
            let object = body
                .as_object_mut()
                .ok_or(Error::InvalidReply("device defaults"))?;
            object.insert("deviceID".into(), json!(id));
            object.insert("name".into(), json!(name));
            let message = format!("Added device {id} ({name:?})");
            (
                Response::DeviceAdded { id },
                Some(post("/rest/config/devices", body)),
                message,
            )
        }
        Request::RemoveDevice { id } => {
            let id = device_id(api, &id)?;
            let current = devices(api)?
                .into_iter()
                .find(|device| device["deviceID"].as_str() == Some(&id))
                .ok_or_else(|| Error::NotFound(format!("device {id}")))?;
            let change = delete(format!("/rest/config/devices/{}", encode(&id)), current);
            let message = format!("Removed device {id}");
            (Response::DeviceRemoved { id }, Some(change), message)
        }
        Request::Share { folder, device } | Request::Unshare { folder, device } => {
            let share = matches!(request, Request::Share { .. });
            let device = device_id(api, &device)?;
            let current = find_folder(folders(api)?, &folder)?;
            if share {
                require_device(&devices(api)?, &device)?;
            }
            let mut members = current["devices"]
                .as_array()
                .cloned()
                .ok_or(Error::InvalidReply("folder devices"))?;
            let already_shared = folder_devices(&current).contains(&device);
            let mutation = if share == already_shared {
                None
            } else {
                if share {
                    members.push(json!({"deviceID": device}));
                } else {
                    members.retain(|member| member["deviceID"].as_str() != Some(&device));
                }
                Some(Mutation {
                    method: Method::Patch,
                    path: format!("/rest/config/folders/{}", encode(&folder)),
                    before: Some(current),
                    body: Some(json!({"devices": members})),
                })
            };
            let (response, message) = if share {
                let message = format!("Shared folder {folder:?} with {device}");
                (Response::Shared { folder, device }, message)
            } else {
                let message = format!("Stopped sharing {folder:?} with {device}");
                (Response::Unshared { folder, device }, message)
            };
            (response, mutation, message)
        }
        Request::List | Request::Status { .. } | Request::Conflicts { .. } => {
            return Err(Error::InvalidArgument("not a change".into()));
        }
    };
    Ok(Plan {
        api_url,
        response,
        message,
        mutation,
    })
}

fn record_key(id: &str) -> String {
    format!("job-v2-{}", blake3::hash(id.as_bytes()).to_hex())
}

fn legacy_key(id: &str) -> String {
    let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("job-{hex}")
}

fn is_record(name: &str) -> bool {
    if let Some(hex) = name.strip_prefix("job-v2-") {
        return hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit());
    }
    name.strip_prefix("job-").is_some_and(|hex| {
        hex.len().is_multiple_of(2) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn legacy_record(jobs: &Path, id: &str, request: &Request) -> Result<Option<Response>, Error> {
    // A legacy filename over NAME_MAX could never have been written.
    if id.len() > (255 - "job-".len()) / 2 {
        return Ok(None);
    }
    let response = read_record::<Response>(&jobs.join(legacy_key(id)))?;
    match (&response, request) {
        (None, _) => Ok(None),
        (Some(Response::FolderRemoved { id: old }), Request::RemoveFolder { id }) if old == id => {
            Ok(response)
        }
        // Other old replies omit input fields or replace the device ID with its canonical form.
        (Some(_), _) => Err(Error::LegacyJob),
    }
}

fn read_record<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, Error> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(invalid),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn save_record(path: &Path, request: &Request, state: JobState) -> Result<(), Error> {
    let job = Job {
        request: request.clone(),
        state,
    };
    atomic_write(path, &serde_json::to_vec(&job).map_err(invalid)?)?;
    File::open(path.parent().ok_or(Error::InvalidRecord)?)?.sync_all()?;
    Ok(())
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
        let Some(name) = name.to_str() else {
            continue;
        };
        if !entry.file_type()?.is_file() {
            continue;
        }
        let modified = entry.metadata()?.modified()?;
        if now
            .duration_since(modified)
            .is_ok_and(|elapsed| elapsed > age)
            && matches(name)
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
    old_files(
        jobs,
        retention,
        |name| {
            is_record(name)
                && !matches!(
                    read_record::<Job>(&jobs.join(name)),
                    Ok(Some(Job {
                        state: JobState::Pending(_),
                        ..
                    }))
                )
        },
        |_| {},
    )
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
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
        {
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

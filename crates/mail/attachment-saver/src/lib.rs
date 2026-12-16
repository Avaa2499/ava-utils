//! Save opaque attachment bytes and retain their source message ID.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Save {
        message_id: String,
        attachments: Vec<Attachment>,
    },
}

/// The filename and bytes fields of a mail-parser attachment.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub filename: Option<String>,
    pub bytes: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub files: Vec<PathBuf>,
    pub warnings: Vec<String>,
    pub stopped: bool,
}

#[derive(Debug)]
pub enum Error {
    InvalidMessageId,
    InvalidSetting(String),
    InvalidRecord(serde_json::Error),
    Conflict(PathBuf),
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMessageId => f.write_str("message ID must contain text and no controls"),
            Self::InvalidSetting(value) => write!(f, "invalid job_memory_days: {value:?}"),
            Self::InvalidRecord(error) => write!(f, "invalid attachment job record: {error}"),
            Self::Conflict(path) => write!(f, "unexpected file at {}", path.display()),
            Self::Stopped => f.write_str("attachment-saver job stopped"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidRecord(error) => Some(error),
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

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let days = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting(days))?;

    let data = ctx.data_dir().canonicalize()?;
    let jobs = data.join("jobs");
    create_folder(&jobs)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))?;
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
    let messages = data.join("messages");
    create_folder(&messages)?;
    sync_dir(&data)?;
    jobs::recover(&jobs, ctx)?;
    clean(&data, None, ctx)?;
    clean(&jobs, Some(retention), ctx)?;
    clean(&messages, None, ctx)?;
    for entry in fs::read_dir(&messages)? {
        if ctx.stopping() {
            break;
        }
        let entry = entry?;
        ctx.progress();
        if entry.file_type()?.is_dir() && jobs::is_digest(&entry.file_name().to_string_lossy()) {
            clean(&entry.path(), None, ctx)?;
        }
    }

    let receipt = jobs.join(format!("job-{}", digest(ctx.job_id())));
    if let Some(response) = jobs::read(&receipt)? {
        return Ok(response);
    }

    let Request::Save {
        message_id,
        attachments,
    } = request;
    if message_id.trim().is_empty() || message_id.chars().any(char::is_control) {
        return Err(Error::InvalidMessageId);
    }
    let mut response = Response {
        files: Vec::new(),
        warnings: Vec::new(),
        stopped: ctx.stopping(),
    };
    if attachments.is_empty() || response.stopped {
        jobs::write(&receipt, &response)?;
        sync_dir(&jobs)?;
        return Ok(response);
    }

    let folder = messages.join(digest(&message_id));
    create_folder(&folder)?;
    sync_dir(&messages)?;
    let origin = folder.join(".message-id");
    match fs::symlink_metadata(&origin) {
        Ok(metadata) => {
            if !metadata.is_file() || fs::read_to_string(&origin)? != message_id {
                return Err(Error::Conflict(origin));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            atomic_write(&origin, message_id.as_bytes())?;
        }
        Err(error) => return Err(error.into()),
    }

    let mut staged = StagedFiles::default();
    let mut reserved = HashSet::new();
    for (index, attachment) in attachments.into_iter().enumerate() {
        if ctx.stopping() {
            response.stopped = true;
            break;
        }
        let fallback = format!("attachment-{}", index + 1);
        let name = match attachment.filename.as_deref() {
            Some(name) if safe_name(name) => name,
            _ => {
                let warning = format!("Used {fallback:?} for a missing or unsafe filename");
                ctx.log(Level::Yellow, &warning);
                response.warnings.push(warning);
                &fallback
            }
        };
        let target = available_name(&folder, name, &mut reserved, ctx)?;
        let Some(target) = target else {
            response.stopped = true;
            break;
        };
        let temp = stage(&target, |file| {
            for chunk in attachment.bytes.chunks(64 * 1024) {
                if ctx.stopping() {
                    return Ok(false);
                }
                file.write_all(chunk)?;
                ctx.progress();
            }
            Ok(true)
        })?;
        let Some(temp) = temp else {
            response.stopped = true;
            break;
        };
        staged.paths.push(temp);
        response.files.push(target);
        ctx.progress();
    }

    sync_dir(&folder)?;
    jobs::apply(&jobs, receipt, staged, response, ctx)
}

fn digest(value: &str) -> String {
    Sha256::digest(value)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn safe_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

fn available_name(
    folder: &Path,
    name: &str,
    reserved: &mut HashSet<PathBuf>,
    ctx: &dyn Ctx<Response>,
) -> io::Result<Option<PathBuf>> {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    for index in 1..=u64::MAX {
        if ctx.stopping() {
            return Ok(None);
        }
        let candidate = if index == 1 {
            name.to_owned()
        } else if ext.is_empty() {
            format!("{stem}-{index}")
        } else {
            format!("{stem}-{index}.{ext}")
        };
        let path = folder.join(candidate);
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if reserved.insert(path.clone()) {
                    return Ok(Some(path));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("no attachment filename is available"))
}

fn create_folder(path: &Path) -> Result<(), Error> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(path)?.is_dir() {
                Ok(())
            } else {
                Err(Error::Conflict(path.into()))
            }
        }
        Err(error) => Err(error.into()),
    }
}

fn clean(
    folder: &Path,
    retention: Option<Duration>,
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        ctx.progress();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let temp = is_temp(&name);
        let age = if temp {
            Duration::from_secs(3_600)
        } else if let Some(retention) = retention.filter(|_| jobs::is_receipt(&name)) {
            retention
        } else {
            continue;
        };
        if entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|elapsed| elapsed > age)
        {
            fs::remove_file(entry.path())?;
            if temp {
                ctx.log(
                    Level::Info,
                    &format!("Removed old temp file {:?}", entry.path()),
                );
            }
        }
    }
    Ok(())
}

fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.rsplit_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

#[derive(Default)]
struct StagedFiles {
    paths: Vec<PathBuf>,
}

impl Drop for StagedFiles {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
    }
}

fn stage(
    target: &Path,
    write: impl FnOnce(&mut File) -> io::Result<bool>,
) -> io::Result<Option<PathBuf>> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid filename"))?;
    let (path, mut file) = loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            target.with_file_name(format!(".{name}.tmp-{}-{sequence:x}", std::process::id()));
        match OpenOptions::new()
            .mode(0o600)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => break (path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let mut staged = StagedFiles { paths: vec![path] };
    if write(&mut file)? {
        file.sync_all()?;
        Ok(staged.paths.pop())
    } else {
        Ok(None)
    }
}

fn atomic_write(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = stage(target, |file| {
        file.write_all(bytes)?;
        Ok(true)
    })?
    .ok_or_else(|| io::Error::other("record write stopped"))?;
    let staged = StagedFiles { paths: vec![temp] };
    fs::rename(&staged.paths[0], target)
}

fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

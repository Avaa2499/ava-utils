//! Store notes as Markdown files and retain replies to completed jobs.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Create {
        title: String,
        body: String,
    },
    Change {
        title: String,
        new_title: Option<String>,
        new_body: Option<String>,
    },
    FindByTitle {
        query: String,
    },
    Delete {
        title: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub title: String,
    pub body: String,
    pub modified_ms: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadableNote {
    pub title: String,
    pub error: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Created {
        title: String,
        modified_ms: u64,
    },
    Changed {
        title: String,
        modified_ms: u64,
    },
    Renamed {
        old_title: String,
        title: String,
        modified_ms: u64,
    },
    Found {
        notes: Vec<Note>,
        unreadable: Vec<UnreadableNote>,
    },
    Deleted {
        title: String,
    },
}

#[derive(Debug)]
pub enum Error {
    InvalidTitle(String),
    InvalidSetting { name: &'static str, value: String },
    AlreadyExists(String),
    NotFound(String),
    InvalidRecord,
    Conflict(PathBuf),
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTitle(title) => write!(f, "invalid note title {title:?}"),
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::AlreadyExists(title) => write!(f, "note {title:?} already exists"),
            Self::NotFound(title) => write!(f, "note {title:?} does not exist"),
            Self::InvalidRecord => f.write_str("invalid notes job record"),
            Self::Conflict(path) => {
                write!(f, "file changed during a notes job: {}", path.display())
            }
            Self::Stopped => f.write_str("notes job stopped"),
            Self::Io(error) => error.fmt(f),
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

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let folder = ctx.setting("folder").unwrap_or_else(|| "notes".into());
    if folder.is_empty() || folder.contains('\0') {
        return Err(Error::InvalidSetting {
            name: "folder",
            value: folder,
        });
    }
    let days = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting {
            name: "job_memory_days",
            value: days,
        })?;

    let data = ctx.data_dir().to_path_buf();
    let folder = data.join(folder);
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs)?;
    let _lock = lock(&jobs, ctx)?;
    jobs::recover(&jobs, ctx)?;
    fs::create_dir_all(&folder)?;
    let folder = folder.canonicalize()?;
    let protected = jobs::failed_temps(&jobs)?;
    prune(
        &folder,
        Duration::from_secs(3_600),
        |name| is_temp(name) && !protected.contains(&folder.join(name)),
        |name| {
            ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
        },
    )?;
    prune(
        &jobs,
        Duration::from_secs(3_600),
        |name| is_temp(name) && !protected.contains(&jobs.join(name)),
        |_| {},
    )?;
    prune(&jobs, retention, jobs::is_reply, |_| {})?;

    if let Request::FindByTitle { query } = request {
        return find(&folder, &query, ctx);
    }

    let key = jobs::key(ctx.job_id());
    if let Some(response) = jobs::reply(&jobs, &key)? {
        return Ok(response);
    }

    let (title, target, old, body) = match request {
        Request::Create { title, body } => {
            validate(&title)?;
            require_absent(&folder, &title)?;
            (title, None, None, Some(body))
        }
        Request::Change {
            title,
            new_title,
            new_body,
        } => {
            validate(&title)?;
            let new_title = new_title.filter(|target| *target != title);
            if let Some(target) = &new_title {
                validate(target)?;
                require_absent(&folder, target)?;
            }
            let path = note_path(&folder, &title);
            let mut file = open_note(&path).map_err(|error| missing(error, &title))?;
            let old = jobs::Identity::from(&file.metadata()?);
            let body = match new_body {
                Some(body) => body,
                None => {
                    let mut body = String::new();
                    file.read_to_string(&mut body)?;
                    body
                }
            };
            (title, new_title, Some(old), Some(body))
        }
        Request::Delete { title } => {
            validate(&title)?;
            let metadata = fs::symlink_metadata(note_path(&folder, &title))
                .map_err(|error| missing(error, &title))?;
            if !metadata.is_file() && !metadata.is_symlink() {
                return Err(Error::Conflict(note_path(&folder, &title)));
            }
            (title, None, Some(jobs::Identity::from(&metadata)), None)
        }
        Request::FindByTitle { query } => return find(&folder, &query, ctx),
    };

    let plan = jobs::Plan {
        key,
        folder,
        title,
        target,
        old,
    };
    jobs::apply(&jobs, plan, body, ctx)
}

fn lock(jobs: &Path, ctx: &dyn Ctx<Response>) -> Result<File, Error> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))?;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::WouldBlock) => {
                if ctx.stopping() {
                    return Err(Error::Stopped);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

fn validate(title: &str) -> Result<(), Error> {
    if title.is_empty()
        || title.starts_with('.')
        || title.contains(['/', '\0'])
        || title.len() > 252
    {
        return Err(Error::InvalidTitle(title.into()));
    }
    Ok(())
}

fn note_path(folder: &Path, title: &str) -> PathBuf {
    folder.join(format!("{title}.md"))
}

fn missing(error: io::Error, title: &str) -> Error {
    if error.kind() == io::ErrorKind::NotFound {
        Error::NotFound(title.into())
    } else {
        error.into()
    }
}

fn require_absent(folder: &Path, title: &str) -> Result<(), Error> {
    match fs::symlink_metadata(note_path(folder, title)) {
        Ok(_) => Err(Error::AlreadyExists(title.into())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn open_note(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ));
    }
    File::open(path)
}

fn modified_ms(metadata: &Metadata) -> io::Result<u64> {
    let elapsed = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(elapsed.as_millis()).map_err(io::Error::other)
}

fn find(folder: &Path, query: &str, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let query = query.to_lowercase();
    let mut notes = Vec::new();
    let mut unreadable = Vec::new();
    for entry in fs::read_dir(folder)? {
        ctx.progress();
        let entry = entry?;
        let name = entry.file_name();
        let Some(title) = name.to_str().and_then(|name| name.strip_suffix(".md")) else {
            continue;
        };
        if validate(title).is_err() || !title.to_lowercase().contains(&query) {
            continue;
        }
        let read = || -> io::Result<Note> {
            let mut file = open_note(&entry.path())?;
            let mut body = String::new();
            file.read_to_string(&mut body)?;
            Ok(Note {
                title: title.into(),
                body,
                modified_ms: modified_ms(&file.metadata()?)?,
            })
        };
        match read() {
            Ok(note) => notes.push(note),
            Err(error) => {
                ctx.log(
                    Level::Yellow,
                    &format!("Cannot read note {title:?}: {error}"),
                );
                unreadable.push(UnreadableNote {
                    title: title.into(),
                    error: error.to_string(),
                });
            }
        }
    }
    notes.sort_by(|a, b| a.title.cmp(&b.title));
    unreadable.sort_by(|a, b| a.title.cmp(&b.title));
    Ok(Response::Found { notes, unreadable })
}

fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.split_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

fn prune(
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
            fs::remove_file(entry.path())?;
            removed(name);
        }
    }
    Ok(())
}

fn stage(target: &Path, bytes: &[u8]) -> io::Result<(PathBuf, Metadata)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid file name"))?;
    loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let id = format!("{}-{sequence}", std::process::id());
        let path = target.with_file_name(format!(".{name}.tmp-{id}"));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            file.metadata()
        })();
        match result {
            Ok(metadata) => return Ok((path, metadata)),
            Err(error) => {
                let _ = fs::remove_file(path);
                return Err(error);
            }
        }
    }
}

fn atomic_write(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let (temp, _) = stage(target, bytes)?;
    if let Err(error) = fs::rename(&temp, target) {
        let _ = fs::remove_file(temp);
        return Err(error);
    }
    Ok(())
}

fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

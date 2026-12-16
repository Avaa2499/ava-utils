//! Search and edit a local vCard address book.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

mod book;
mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    List,
    Find {
        query: String,
    },
    Add {
        name: String,
        emails: Vec<String>,
        phones: Vec<String>,
    },
    Change {
        uid: String,
        name: Option<String>,
        emails: Option<Vec<String>>,
        phones: Option<Vec<String>>,
    },
    Delete {
        uid: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    /// A card without a UID can be found but cannot be changed or deleted by UID.
    pub uid: Option<String>,
    pub name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub outcome: Outcome,
    pub problems: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Found(Vec<Contact>),
    Added(Contact),
    Changed(Contact),
    Deleted(String),
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidContact,
    NotFound(String),
    AmbiguousUid(String),
    InvalidRecord,
    Conflict(PathBuf),
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidContact => f.write_str("a contact needs a name and valid text fields"),
            Self::NotFound(uid) => write!(f, "contact {uid:?} does not exist"),
            Self::AmbiguousUid(uid) => write!(f, "more than one contact has UID {uid:?}"),
            Self::InvalidRecord => f.write_str("invalid contacts job record"),
            Self::Conflict(path) => write!(
                f,
                "contacts file changed during the job: {}",
                path.display()
            ),
            Self::Stopped => f.write_str("contacts job stopped"),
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
    let setting = ctx.setting("file").unwrap_or_else(|| "contacts.vcf".into());
    let invalid_file = || Error::InvalidSetting {
        name: "file",
        value: setting.clone(),
    };
    let file = Path::new(&setting);
    let name = file.file_name().ok_or_else(invalid_file)?;
    if setting.contains('\0') || setting.ends_with(['/', '\\']) || is_temp(&name.to_string_lossy())
    {
        return Err(invalid_file());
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

    let data = ctx.data_dir().canonicalize()?;
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs)?;
    let _lock = lock(&jobs, ctx)?;
    jobs::recover(&jobs, ctx)?;

    let file = data.join(file);
    let parent = file.parent().ok_or_else(invalid_file)?;
    fs::create_dir_all(parent)?;
    let parent = parent.canonicalize()?;
    if parent.starts_with(&jobs) || parent.join(name) == jobs {
        return Err(invalid_file());
    }
    let file = parent.join(name);
    let protected = jobs::failed_temps(&jobs)?;
    prune(
        &data,
        |s| is_temp(s) && !protected.contains(&data.join(s)),
        Duration::from_secs(3600),
        true,
        ctx,
    )?;
    if parent != data {
        let prefix = format!(".{}.tmp-", name.to_string_lossy());
        prune(
            &parent,
            |s| {
                is_temp(s)
                    && (parent.starts_with(&data) || s.starts_with(&prefix))
                    && !protected.contains(&parent.join(s))
            },
            Duration::from_secs(3600),
            true,
            ctx,
        )?;
    }
    prune(
        &jobs,
        |s| is_temp(s) && !protected.contains(&jobs.join(s)),
        Duration::from_secs(3600),
        true,
        ctx,
    )?;
    prune(&jobs, jobs::is_reply, retention, false, ctx)?;

    let key = jobs::key(ctx.job_id());
    if !matches!(request, Request::List | Request::Find { .. })
        && let Some(reply) = jobs::reply(&jobs, &key)?
    {
        return Ok(reply);
    }
    check_stop(ctx)?;

    let original = jobs::Identity::at(&file)?;
    let mut source = read_book(&file, ctx)?;
    let book = book::Book::read(&source, ctx)?;
    let outcome = match request {
        Request::List => return Ok(book.find("")),
        Request::Find { query } => return Ok(book.find(&query)),
        Request::Add {
            name,
            emails,
            phones,
        } => {
            let contact = Contact {
                uid: Some(format!("urn:x-ava-utils:{}", cards::new_uid())),
                name,
                emails,
                phones,
            };
            book::validate(&contact)?;
            if !source.is_empty() && !source.ends_with('\n') {
                source.push_str("\r\n");
            }
            source.push_str(&book::encode(&contact));
            Outcome::Added(contact)
        }
        Request::Change {
            uid,
            name,
            emails,
            phones,
        } => {
            let (contact, updated, range) = book.change(&source, &uid, name, emails, phones)?;
            source.replace_range(range, &updated);
            Outcome::Changed(contact)
        }
        Request::Delete { uid } => {
            source.replace_range(book.range(book.by_uid(&uid)?), "");
            Outcome::Deleted(uid)
        }
    };
    check_stop(ctx)?;
    jobs::apply(
        &jobs,
        &key,
        &file,
        (source.as_bytes(), original),
        &Response {
            outcome,
            problems: book.problems,
        },
        ctx,
    )
}

fn read_book(path: &Path, ctx: &mut dyn Ctx<Response>) -> Result<String, Error> {
    ctx.progress();
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "expected a regular file").into(),
            );
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error.into()),
    }
    let mut file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    let mut chunk = [0; 64 * 1024];
    loop {
        check_stop(ctx)?;
        let count = match file.read(&mut chunk) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..count]);
        ctx.progress();
    }
    let mut source = String::from_utf8(bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if source.starts_with('\u{feff}') {
        source.drain(..'\u{feff}'.len_utf8());
    }
    if source.contains('\0') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "NUL in vCard file").into());
    }
    Ok(source)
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

fn check_stop(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        Err(Error::Stopped)
    } else {
        Ok(())
    }
}

fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.rsplit_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

fn prune(
    folder: &Path,
    matches: impl Fn(&str) -> bool,
    age: Duration,
    log: bool,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        check_stop(ctx)?;
        ctx.progress();
        let entry = entry?;
        if matches(&entry.file_name().to_string_lossy())
            && entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|elapsed| elapsed > age)
        {
            fs::remove_file(entry.path())?;
            if log {
                ctx.log(
                    Level::Info,
                    &format!("Removed old temp file {}", entry.path().display()),
                );
            }
        }
    }
    Ok(())
}
